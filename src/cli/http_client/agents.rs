//! Agent Observatory REST and SSE HTTP client methods (AO-064).

use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use cortex::app::agent_observatory_detail::RunDetail;
use cortex::app::agent_observatory_ops::ObservatoryStatusResponse;
use reqwest::header::{ACCEPT, HeaderValue};
use reqwest::{Method, Response, StatusCode};
use url::Url;

use super::HttpClient;
use super::helpers::{map_send_error, preview_body};
use crate::cli::args::{AgentsEventsArgs, AgentsListArgs, AgentsRepositoriesArgs, AgentsWatchArgs};
use crate::cli::output::agents::{AgentsEventsPage, AgentsRepositoriesPage, AgentsRunsPage};

/// Long-lived SSE watch deadline so active stream sessions are not cut off by
/// the default 10-minute unary request timeout.
const STREAM_WATCH_TIMEOUT: Duration = Duration::from_secs(86_400 * 365);

pub(crate) fn build_encoded_url(
    base: &Url,
    segments: &[&str],
    query_pairs: &[(&str, String)],
) -> Result<Url> {
    let mut url = base.clone();
    {
        let mut path_segments = url
            .path_segments_mut()
            .map_err(|()| anyhow!("base URL cannot be a base: {base}"))?;
        path_segments.pop_if_empty();
        for segment in segments {
            path_segments.push(segment);
        }
    }
    if !query_pairs.is_empty() {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in query_pairs {
            pairs.append_pair(key, value);
        }
    }
    Ok(url)
}

pub(crate) fn list_query_pairs(args: &AgentsListArgs) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::new();
    if let Some(id) = args.repository_id {
        pairs.push(("repository_id", id.to_string()));
    }
    if let Some(id) = args.worktree_id {
        pairs.push(("worktree_id", id.to_string()));
    }
    if let Some(v) = &args.branch {
        pairs.push(("branch", v.clone()));
    }
    for status in &args.statuses {
        pairs.push(("status", status.clone()));
    }
    for tool in &args.tools {
        pairs.push(("tool", tool.clone()));
    }
    if let Some(v) = &args.host {
        pairs.push(("host", v.clone()));
    }
    if let Some(v) = &args.query {
        pairs.push(("query", v.clone()));
    }
    if let Some(v) = &args.since {
        pairs.push(("since", v.clone()));
    }
    if let Some(v) = &args.until {
        pairs.push(("until", v.clone()));
    }
    if args.active_only {
        pairs.push(("active_only", "true".to_string()));
    }
    if let Some(v) = &args.cursor {
        pairs.push(("cursor", v.clone()));
    }
    if let Some(limit) = args.limit {
        pairs.push(("limit", limit.to_string()));
    }
    pairs
}

pub(crate) fn events_query_pairs(args: &AgentsEventsArgs) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::new();
    for kind in &args.kinds {
        pairs.push(("kind", kind.clone()));
    }
    if let Some(v) = args.severity_min {
        pairs.push(("severity_min", v.to_string()));
    }
    if let Some(v) = &args.actor_key {
        pairs.push(("actor_key", v.clone()));
    }
    if let Some(v) = &args.trace_id {
        pairs.push(("trace_id", v.clone()));
    }
    if let Some(v) = &args.query {
        pairs.push(("query", v.clone()));
    }
    if let Some(v) = &args.since {
        pairs.push(("since", v.clone()));
    }
    if let Some(v) = &args.until {
        pairs.push(("until", v.clone()));
    }
    if args.include_payload {
        pairs.push(("include", "payload".to_string()));
    }
    if args.asc {
        pairs.push(("order", "asc".to_string()));
    }
    if let Some(v) = &args.cursor {
        pairs.push(("cursor", v.clone()));
    }
    if let Some(limit) = args.limit {
        pairs.push(("limit", limit.to_string()));
    }
    pairs
}

pub(crate) fn repositories_query_pairs(
    args: &AgentsRepositoriesArgs,
) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::new();
    if let Some(v) = &args.host {
        pairs.push(("host", v.clone()));
    }
    if let Some(v) = &args.query {
        pairs.push(("query", v.clone()));
    }
    if args.active_runs_only {
        pairs.push(("active_runs_only", "true".to_string()));
    }
    if args.include_removed {
        pairs.push(("include_removed", "true".to_string()));
    }
    if let Some(v) = &args.since {
        pairs.push(("since", v.clone()));
    }
    if let Some(v) = &args.until {
        pairs.push(("until", v.clone()));
    }
    if let Some(v) = &args.cursor {
        pairs.push(("cursor", v.clone()));
    }
    if let Some(limit) = args.limit {
        pairs.push(("limit", limit.to_string()));
    }
    pairs
}

pub(crate) fn watch_query_pairs(args: &AgentsWatchArgs) -> Vec<(&'static str, String)> {
    let mut pairs = Vec::new();
    if let Some(id) = args.repository_id {
        pairs.push(("repository_id", id.to_string()));
    }
    if let Some(id) = args.worktree_id {
        pairs.push(("worktree_id", id.to_string()));
    }
    if let Some(v) = &args.run_key {
        pairs.push(("run_key", v.clone()));
    }
    pairs
}

impl HttpClient {
    async fn get_encoded_json<Resp>(&self, url: Url, display_path: &str) -> Result<Resp>
    where
        Resp: serde::de::DeserializeOwned,
    {
        let send = || async { self.inner.request(Method::GET, url.clone()).send().await };
        self.execute_with_retry(send, display_path).await
    }

    pub(crate) async fn agents_list(&self, args: &AgentsListArgs) -> Result<AgentsRunsPage> {
        let url = build_encoded_url(
            &self.base_url,
            &["api", "agent-runs"],
            &list_query_pairs(args),
        )?;
        self.get_encoded_json(url, "/api/agent-runs").await
    }

    pub(crate) async fn agents_show(&self, run_key: &str) -> Result<RunDetail> {
        let url = build_encoded_url(&self.base_url, &["api", "agent-runs", run_key], &[])?;
        self.get_encoded_json(url, "/api/agent-runs/{run_key}")
            .await
    }

    pub(crate) async fn agents_events(&self, args: &AgentsEventsArgs) -> Result<AgentsEventsPage> {
        let url = build_encoded_url(
            &self.base_url,
            &["api", "agent-runs", &args.run_key, "events"],
            &events_query_pairs(args),
        )?;
        self.get_encoded_json(url, "/api/agent-runs/{run_key}/events")
            .await
    }

    pub(crate) async fn agents_repositories(
        &self,
        args: &AgentsRepositoriesArgs,
    ) -> Result<AgentsRepositoriesPage> {
        let url = build_encoded_url(
            &self.base_url,
            &["api", "repositories"],
            &repositories_query_pairs(args),
        )?;
        self.get_encoded_json(url, "/api/repositories").await
    }

    pub(crate) async fn agents_status(&self) -> Result<ObservatoryStatusResponse> {
        self.get_json::<(), _>("/api/agent-observatory/status", None)
            .await
    }

    /// Open an authenticated SSE stream against `GET /api/agent-runs/stream`.
    pub(crate) async fn agents_watch_stream(
        &self,
        args: &AgentsWatchArgs,
        last_event_id: Option<&str>,
    ) -> Result<Response> {
        let url = build_encoded_url(
            &self.base_url,
            &["api", "agent-runs", "stream"],
            &watch_query_pairs(args),
        )?;
        let mut req = self
            .inner
            .request(Method::GET, url)
            .timeout(STREAM_WATCH_TIMEOUT)
            .header(ACCEPT, HeaderValue::from_static("text/event-stream"));
        if let Some(id) = last_event_id {
            let value = HeaderValue::from_str(id)
                .context("invalid Last-Event-ID value for agents watch")?;
            req = req.header("last-event-id", value);
        }
        let resp = req
            .send()
            .await
            .map_err(|err| map_send_error(err, &self.base_url))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp.bytes().await.unwrap_or_default();
        let preview = preview_body(&body);
        match status {
            StatusCode::UNAUTHORIZED => {
                bail!("authentication failed (401) on /api/agent-runs/stream: {preview}")
            }
            StatusCode::FORBIDDEN => {
                bail!("forbidden (403) on /api/agent-runs/stream: {preview}")
            }
            StatusCode::TOO_MANY_REQUESTS => {
                bail!("stream client limit reached (429) on /api/agent-runs/stream: {preview}")
            }
            other => {
                bail!("stream request failed ({other}) on /api/agent-runs/stream: {preview}")
            }
        }
    }
}
