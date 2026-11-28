//! Bounded human-readable and JSON formatters for `cortex agents` (AO-064).

use anyhow::{Context, Result};
use cortex::agent_observatory::stream::Frame;
use cortex::app::agent_observatory::Pagination;
use cortex::app::agent_observatory_detail::RunDetail;
use cortex::app::agent_observatory_ops::ObservatoryStatusResponse;
use cortex::app::{ObservatoryEventRow, ObservatoryRepositoryRow, ObservatoryRunRow};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AgentsRunsPage {
    pub runs: Vec<ObservatoryRunRow>,
    pub pagination: Pagination,
    pub as_of: String,
    pub stream_cursor: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AgentsEventsPage {
    pub run_key: String,
    pub events: Vec<ObservatoryEventRow>,
    pub pagination: Pagination,
    pub as_of: String,
    pub stream_cursor: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AgentsRepositoriesPage {
    pub repositories: Vec<ObservatoryRepositoryRow>,
    pub pagination: Pagination,
    pub as_of: String,
    pub stream_cursor: String,
}

fn bound_cell(input: &str, max_chars: usize) -> String {
    let single_line: String = input
        .chars()
        .map(|c| match c {
            '\n' | '\r' | '\t' => ' ',
            other => other,
        })
        .collect();
    let count = single_line.chars().count();
    if count <= max_chars {
        return single_line;
    }
    if max_chars <= 1 {
        return "…".to_string();
    }
    let mut out: String = single_line.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

pub(crate) fn format_runs_table(page: &AgentsRunsPage) -> String {
    let mut out = String::new();
    if page.runs.is_empty() {
        out.push_str("No agent runs found.\n");
    } else {
        out.push_str(&format!(
            "{:<10} {:<10} {:<16} {:<18} {:>6} {:<24} {}\n",
            "STATUS", "TOOL", "HOST", "BRANCH", "EVENTS", "LAST_ACTIVITY", "RUN_KEY"
        ));
        for run in &page.runs {
            let branch = run.primary_branch.as_deref().unwrap_or("-");
            out.push_str(&format!(
                "{:<10} {:<10} {:<16} {:<18} {:>6} {:<24} {}\n",
                bound_cell(&run.status, 10),
                bound_cell(&run.tool, 10),
                bound_cell(&run.hostname, 16),
                bound_cell(branch, 18),
                run.event_count,
                bound_cell(&run.last_activity_at, 24),
                bound_cell(&run.run_key, 48),
            ));
        }
    }
    out.push_str(&format!(
        "as_of={} stream_cursor={} count={} truncated={}\n",
        page.as_of,
        page.stream_cursor,
        page.runs.len(),
        page.pagination.truncated
    ));
    if let Some(cursor) = &page.pagination.next_cursor {
        out.push_str(&format!("next_cursor={cursor}\n"));
    }
    out
}

pub(crate) fn format_run_detail(detail: &RunDetail) -> String {
    let r = &detail.run;
    let mut out = String::new();
    out.push_str(&format!("run_key: {}\n", bound_cell(&r.run_key, 120)));
    out.push_str(&format!(
        "status: {} ({})\n",
        bound_cell(&r.status, 16),
        bound_cell(&r.status_reason, 64)
    ));
    out.push_str(&format!(
        "tool: {}  host: {}  session: {}\n",
        bound_cell(&r.tool, 24),
        bound_cell(&r.hostname, 32),
        bound_cell(&r.native_session_id, 48)
    ));
    out.push_str(&format!(
        "branch: {}  head: {}  events: {}  errors: {}\n",
        bound_cell(r.primary_branch.as_deref().unwrap_or("-"), 40),
        bound_cell(r.current_head_sha.as_deref().unwrap_or("-"), 12),
        r.event_count,
        r.error_count
    ));
    out.push_str(&format!(
        "started_at: {}  last_activity_at: {}\n",
        r.started_at, r.last_activity_at
    ));
    if !detail.available_event_kinds.is_empty() {
        out.push_str(&format!(
            "event_kinds: {}\n",
            detail.available_event_kinds.join(", ")
        ));
    }
    out.push_str(&format!(
        "actors: {}  worktree_evidence: {}  stream_cursor: {}\n",
        detail.actors.len(),
        detail.worktree_evidence.len(),
        detail.latest_stream_cursor
    ));
    if let Some(commit) = &detail.commit_summary {
        out.push_str(&format!(
            "latest_commit: {} {}\n",
            bound_cell(&commit.sha, 12),
            bound_cell(&commit.subject, 72)
        ));
    }
    out
}

pub(crate) fn format_events_table(page: &AgentsEventsPage) -> String {
    let mut out = String::new();
    out.push_str(&format!("run_key: {}\n", bound_cell(&page.run_key, 120)));
    if page.events.is_empty() {
        out.push_str("No events found.\n");
    } else {
        out.push_str(&format!(
            "{:<24} {:<15} {:<8} {}\n",
            "OBSERVED_AT", "KIND", "SEV", "SUMMARY"
        ));
        for ev in &page.events {
            let text = if ev.summary.is_empty() {
                ev.title.as_str()
            } else {
                ev.summary.as_str()
            };
            out.push_str(&format!(
                "{:<24} {:<15} {:<8} {}\n",
                bound_cell(&ev.observed_at, 24),
                bound_cell(&ev.kind, 15),
                bound_cell(&ev.severity, 8),
                bound_cell(text, 72),
            ));
            if let Some(payload) = &ev.payload_json {
                out.push_str(&format!("  payload: {}\n", bound_cell(payload, 96)));
            }
        }
    }
    out.push_str(&format!(
        "as_of={} stream_cursor={} count={} truncated={}\n",
        page.as_of,
        page.stream_cursor,
        page.events.len(),
        page.pagination.truncated
    ));
    if let Some(cursor) = &page.pagination.next_cursor {
        out.push_str(&format!("next_cursor={cursor}\n"));
    }
    out
}

pub(crate) fn format_repositories_table(page: &AgentsRepositoriesPage) -> String {
    let mut out = String::new();
    if page.repositories.is_empty() {
        out.push_str("No repositories found.\n");
    } else {
        out.push_str(&format!(
            "{:<6} {:<20} {:<16} {:>4} {:>6} {:<24} {}\n",
            "ID", "NAME", "HOST", "WT", "ACTIVE", "LAST_SEEN", "PATH"
        ));
        for repo in &page.repositories {
            out.push_str(&format!(
                "{:<6} {:<20} {:<16} {:>4} {:>6} {:<24} {}\n",
                repo.id,
                bound_cell(&repo.name, 20),
                bound_cell(&repo.hostname, 16),
                repo.worktree_count,
                repo.active_run_count,
                bound_cell(&repo.last_seen_at, 24),
                bound_cell(&repo.primary_path, 48),
            ));
        }
    }
    out.push_str(&format!(
        "as_of={} stream_cursor={} count={} truncated={}\n",
        page.as_of,
        page.stream_cursor,
        page.repositories.len(),
        page.pagination.truncated
    ));
    if let Some(cursor) = &page.pagination.next_cursor {
        out.push_str(&format!("next_cursor={cursor}\n"));
    }
    out
}

pub(crate) fn format_status(status: &ObservatoryStatusResponse) -> String {
    let mut out = String::new();
    let total_lag: u64 = status.projector.cursors.iter().map(|c| c.lag_rows).sum();
    let proj_health = status
        .projector
        .health
        .as_ref()
        .map(|h| h.status.as_str())
        .unwrap_or("unobserved");
    let git_health = status
        .git_observer
        .health
        .as_ref()
        .map(|h| h.status.as_str())
        .unwrap_or("unobserved");
    out.push_str(&format!(
        "Agent Observatory: enabled={} schema_version={} projection_version={}\n",
        status.enabled, status.schema_version, status.projection_version
    ));
    out.push_str(&format!(
        "projector: running={} health={} total_lag={}\n",
        status.projector.running, proj_health, total_lag
    ));
    out.push_str(&format!(
        "git_observer: enabled={} health={} repositories={} active_worktrees={} removed_worktrees={}\n",
        status.git_observer.enabled,
        git_health,
        status.git_observer.repositories,
        status.git_observer.active_worktrees,
        status.git_observer.removed_worktrees
    ));
    out.push_str(&format!(
        "stream: active_clients={}/{} outbox_latest={} outbox_count={}\n",
        status.stream.active_clients,
        status.stream.max_clients,
        status.stream.outbox_latest_id.as_deref().unwrap_or("-"),
        status.stream.outbox_count
    ));
    out.push_str(&format!(
        "otlp: spans={} metrics={}\n",
        status.otlp.spans_count, status.otlp.metric_points_count
    ));
    out.push_str(&format!(
        "web: embedded={} source_revision={} next={}\n",
        status.web.embedded,
        status.web.source_revision.as_deref().unwrap_or("-"),
        status.web.next_version.as_deref().unwrap_or("-")
    ));
    if !status.warnings.is_empty() {
        out.push_str("warnings:\n");
        for w in &status.warnings {
            out.push_str(&format!("  - {}\n", bound_cell(w, 120)));
        }
    }
    out
}

/// Format a single Agent Observatory stream frame for stdout.
///
/// In `--json` mode, guarantees one compact JSON object per line matching
/// Contract §11.
pub(crate) fn format_watch_frame(frame: &Frame, json: bool) -> Result<String> {
    let parsed: Value = serde_json::from_str(&frame.data)
        .with_context(|| format!("invalid stream frame JSON for id={}", frame.id))?;
    if json {
        return Ok(serde_json::to_string(&parsed)?);
    }
    let occurred = parsed
        .get("occurred_at")
        .or_else(|| parsed.get("observed_at"))
        .and_then(Value::as_str)
        .unwrap_or("-");
    let run_key = parsed
        .get("run_key")
        .or_else(|| parsed.get("entity_key"))
        .and_then(Value::as_str)
        .unwrap_or("-");
    let summary = parsed
        .get("data")
        .or_else(|| parsed.get("payload"))
        .and_then(|p| {
            p.get("summary")
                .or_else(|| p.get("reason"))
                .or_else(|| p.get("status"))
        })
        .and_then(Value::as_str)
        .unwrap_or("");
    Ok(format!(
        "{:<8} {:<24} {:<18} {:<32} {}",
        bound_cell(&frame.id, 8),
        bound_cell(occurred, 24),
        bound_cell(&frame.event, 18),
        bound_cell(run_key, 32),
        bound_cell(summary, 64),
    )
    .trim_end()
    .to_string())
}
