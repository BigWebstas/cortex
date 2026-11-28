//! Streaming `cortex agents watch` implementation for Local and HTTP modes (AO-064).
//!
//! Contract §11 guarantees:
//! - HTTP mode streams `GET /api/agent-runs/stream` (SSE).
//! - Local mode subscribes to the same in-process [`StreamHub`] service.
//! - Each event is emitted once.
//! - `--json` emits one compact JSON object per line.
//! - Ctrl-C / cancellation exits cleanly with `Ok(())` (exit code 0).

use std::collections::HashSet;
use std::future::Future;
use std::io::{self, Write};

use anyhow::{Result, bail};
use cortex::agent_observatory::stream::{Filter, Frame, StreamHub};

use crate::cli::args::AgentsWatchArgs;
use crate::cli::output::agents::format_watch_frame;
use crate::cli::run::CliMode;

/// Incremental Server-Sent Events parser matching RFC / WHATWG SSE framing.
#[derive(Debug, Default)]
pub(crate) struct SseParser {
    buf: Vec<u8>,
    id: Option<String>,
    event: Option<String>,
    data_lines: Vec<String>,
}

impl SseParser {
    pub(crate) fn push_chunk(&mut self, bytes: &[u8]) -> Vec<Frame> {
        self.buf.extend_from_slice(bytes);
        let mut frames = Vec::new();
        while let Some(newline_pos) = self.buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.buf.drain(..=newline_pos).collect();
            line_bytes.pop(); // trailing '\n'
            if line_bytes.last() == Some(&b'\r') {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            if let Some(frame) = self.process_line(&line) {
                frames.push(frame);
            }
        }
        frames
    }

    pub(crate) fn finish(&mut self) -> Vec<Frame> {
        let mut frames = Vec::new();
        if !self.buf.is_empty() {
            let tail = String::from_utf8_lossy(&self.buf).into_owned();
            self.buf.clear();
            let line = tail.strip_suffix('\r').unwrap_or(&tail);
            if let Some(frame) = self.process_line(line) {
                frames.push(frame);
            }
        }
        if let Some(frame) = self.dispatch_frame() {
            frames.push(frame);
        }
        frames
    }

    fn process_line(&mut self, line: &str) -> Option<Frame> {
        if line.is_empty() {
            return self.dispatch_frame();
        }
        if line.starts_with(':') {
            // Comment / keepalive line.
            return None;
        }
        let (field, value) = match line.split_once(':') {
            Some((f, v)) => (f, v.strip_prefix(' ').unwrap_or(v)),
            None => (line, ""),
        };
        match field {
            "id" => self.id = Some(value.to_string()),
            "event" => self.event = Some(value.to_string()),
            "data" => self.data_lines.push(value.to_string()),
            _ => {}
        }
        None
    }

    fn dispatch_frame(&mut self) -> Option<Frame> {
        if self.data_lines.is_empty() {
            self.event = None;
            return None;
        }
        let data = self.data_lines.join("\n");
        self.data_lines.clear();
        let event = self.event.take().unwrap_or_else(|| "message".to_string());
        let id = self.id.clone().unwrap_or_default();
        Some(Frame { id, event, data })
    }
}

pub(crate) async fn run_agents_watch(mode: &CliMode, args: AgentsWatchArgs) -> Result<()> {
    let mut stdout = io::stdout();
    run_agents_watch_with(mode, args, &mut stdout, async {
        let _ = tokio::signal::ctrl_c().await;
    })
    .await
}

pub(crate) async fn run_agents_watch_with<W, F>(
    mode: &CliMode,
    args: AgentsWatchArgs,
    out: &mut W,
    cancel: F,
) -> Result<()>
where
    W: Write,
    F: Future<Output = ()>,
{
    tokio::pin!(cancel);
    let mut seen_ids = HashSet::<String>::new();

    match mode {
        CliMode::Local(service) => {
            let hub = StreamHub::new(&service.observatory_config().stream);
            let filter = Filter {
                run_key: args.run_key.clone(),
                repository_id: args.repository_id,
                worktree_id: args.worktree_id,
            };
            let Some(mut subscription) = hub.subscribe(service.clone(), args.after, filter) else {
                bail!("observatory stream client limit reached");
            };
            loop {
                tokio::select! {
                    biased;
                    _ = &mut cancel => return Ok(()),
                    next = subscription.next() => {
                        let Some(frame) = next else {
                            return Ok(());
                        };
                        emit_frame_once(&frame, args.json, &mut seen_ids, out)?;
                    }
                }
            }
        }
        CliMode::Http(client) => {
            let initial_id = args.after.map(|id| id.to_string());
            let mut resp = tokio::select! {
                biased;
                _ = &mut cancel => return Ok(()),
                res = client.agents_watch_stream(&args, initial_id.as_deref()) => res?,
            };
            let mut parser = SseParser::default();
            loop {
                tokio::select! {
                    biased;
                    _ = &mut cancel => return Ok(()),
                    chunk = resp.chunk() => {
                        match chunk? {
                            Some(bytes) => {
                                for frame in parser.push_chunk(&bytes) {
                                    emit_frame_once(&frame, args.json, &mut seen_ids, out)?;
                                }
                            }
                            None => {
                                for frame in parser.finish() {
                                    emit_frame_once(&frame, args.json, &mut seen_ids, out)?;
                                }
                                return Ok(());
                            }
                        }
                    }
                }
            }
        }
    }
}

fn emit_frame_once<W: Write>(
    frame: &Frame,
    json: bool,
    seen_ids: &mut HashSet<String>,
    out: &mut W,
) -> Result<()> {
    if !frame.id.is_empty() && !seen_ids.insert(frame.id.clone()) {
        return Ok(());
    }
    let line = format_watch_frame(frame, json)?;
    writeln!(out, "{line}")?;
    out.flush()?;
    Ok(())
}
