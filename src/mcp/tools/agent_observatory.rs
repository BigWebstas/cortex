//! Read-only MCP tool handlers for Agent Observatory (AO-063).
//!
//! All five actions call the exact same `CortexService` query methods as the
//! REST routes while applying strict unknown-field rejection and lower MCP
//! page caps with explicit `pagination.truncated` reporting.

use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::app::agent_observatory::Page;
use crate::db::agent_observatory::{
    AgentEventKind, AgentEventQuery, AgentRunQuery, ObservatoryEventRow, ObservatoryRunRow,
    RunStatus,
};

use super::super::AppState;
use super::super::agent_observatory_schema::{
    MCP_EVENTS_DEFAULT_LIMIT, MCP_EVENTS_MAX_LIMIT, MCP_RUNS_DEFAULT_LIMIT, MCP_RUNS_MAX_LIMIT,
};
use super::{action_payload, invalid_input};

/// Accepts either a positive JSON integer or a positive decimal string (`Id` contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ObservatoryId(i64);

impl<'de> Deserialize<'de> for ObservatoryId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum RawId {
            Int(i64),
            Str(String),
        }

        let value = match RawId::deserialize(deserializer)? {
            RawId::Int(v) => v,
            RawId::Str(s) => {
                if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(serde::de::Error::custom(
                        "expected positive integer or decimal digit string",
                    ));
                }
                s.parse::<i64>()
                    .map_err(|_| serde::de::Error::custom("identifier out of range"))?
            }
        };
        if value <= 0 {
            return Err(serde::de::Error::custom("identifier must be positive"));
        }
        Ok(Self(value))
    }
}

#[derive(Debug, Default)]
struct StringOrVec(Vec<String>);

impl<'de> Deserialize<'de> for StringOrVec {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            One(String),
            Many(Vec<String>),
        }

        match Raw::deserialize(deserializer)? {
            Raw::One(single) => Ok(Self(vec![single])),
            Raw::Many(many) => Ok(Self(many)),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRunsInput {
    repository_id: Option<ObservatoryId>,
    worktree_id: Option<ObservatoryId>,
    branch: Option<String>,
    #[serde(default)]
    status: StringOrVec,
    #[serde(default)]
    tool: StringOrVec,
    host: Option<String>,
    query: Option<String>,
    since: Option<String>,
    until: Option<String>,
    #[serde(default)]
    active_only: bool,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRunInput {
    run_key: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentRunEventsInput {
    run_key: String,
    #[serde(default)]
    kind: StringOrVec,
    severity_min: Option<i64>,
    actor_key: Option<String>,
    trace_id: Option<String>,
    query: Option<String>,
    since: Option<String>,
    until: Option<String>,
    include: Option<String>,
    order: Option<String>,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepositoryRunsInput {
    repository_id: ObservatoryId,
    worktree_id: Option<ObservatoryId>,
    branch: Option<String>,
    #[serde(default)]
    status: StringOrVec,
    #[serde(default)]
    tool: StringOrVec,
    host: Option<String>,
    query: Option<String>,
    since: Option<String>,
    until: Option<String>,
    #[serde(default)]
    active_only: bool,
    cursor: Option<String>,
    limit: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentObservatoryStatusInput {}

#[derive(Serialize)]
struct RunPageResponse {
    runs: Vec<ObservatoryRunRow>,
    pagination: crate::app::agent_observatory::Pagination,
    as_of: String,
    stream_cursor: String,
}

#[derive(Serialize)]
struct EventPageResponse {
    run_key: String,
    events: Vec<ObservatoryEventRow>,
    pagination: crate::app::agent_observatory::Pagination,
    as_of: String,
    stream_cursor: String,
}

fn validate_statuses(statuses: &[String]) -> anyhow::Result<()> {
    for raw in statuses {
        RunStatus::from_str(raw)
            .map_err(|_| invalid_input(format!("invalid status filter: '{raw}'")))?;
    }
    Ok(())
}

fn validate_kinds(kinds: &[String]) -> anyhow::Result<()> {
    for raw in kinds {
        AgentEventKind::from_str(raw)
            .map_err(|_| invalid_input(format!("invalid event kind filter: '{raw}'")))?;
    }
    Ok(())
}

fn bounded_limit(
    requested: Option<usize>,
    default_limit: usize,
    max_limit: usize,
) -> anyhow::Result<usize> {
    match requested {
        None => Ok(default_limit),
        Some(0) => Err(invalid_input("limit must be at least 1".to_string())),
        Some(value) => Ok(value.min(max_limit)),
    }
}

fn into_run_page(page: Page<ObservatoryRunRow>) -> RunPageResponse {
    RunPageResponse {
        runs: page.items,
        pagination: page.pagination,
        as_of: page.as_of,
        stream_cursor: page.stream_cursor,
    }
}

pub(in super::super) async fn tool_agent_runs(
    state: &AppState,
    args: Value,
) -> anyhow::Result<Value> {
    let req: AgentRunsInput = action_payload(args, "agent_runs")?;
    validate_statuses(&req.status.0)?;
    let limit = bounded_limit(req.limit, MCP_RUNS_DEFAULT_LIMIT, MCP_RUNS_MAX_LIMIT)?;
    let page = state
        .service
        .observatory_runs(
            AgentRunQuery {
                repository_id: req.repository_id.map(|id| id.0),
                worktree_id: req.worktree_id.map(|id| id.0),
                branch: req.branch,
                statuses: req.status.0,
                tools: req.tool.0,
                host: req.host,
                query: req.query,
                since: req.since,
                until: req.until,
                active_only: req.active_only,
                ..Default::default()
            },
            req.cursor,
            limit,
        )
        .await?;
    Ok(serde_json::to_value(into_run_page(page))?)
}

pub(in super::super) async fn tool_agent_run(
    state: &AppState,
    args: Value,
) -> anyhow::Result<Value> {
    let req: AgentRunInput = action_payload(args, "agent_run")?;
    let detail = state.service.observatory_run(req.run_key).await?;
    Ok(serde_json::to_value(detail)?)
}

pub(in super::super) async fn tool_agent_run_events(
    state: &AppState,
    args: Value,
) -> anyhow::Result<Value> {
    let req: AgentRunEventsInput = action_payload(args, "agent_run_events")?;
    validate_kinds(&req.kind.0)?;
    let asc = match req.order.as_deref() {
        None | Some("desc") => false,
        Some("asc") => true,
        Some(other) => {
            return Err(invalid_input(format!(
                "invalid order '{other}'; expected 'asc' or 'desc'"
            )));
        }
    };
    let include_payload = match req.include.as_deref() {
        None => false,
        Some("payload") => true,
        Some(other) => {
            return Err(invalid_input(format!(
                "invalid include '{other}'; expected 'payload'"
            )));
        }
    };
    let limit = bounded_limit(req.limit, MCP_EVENTS_DEFAULT_LIMIT, MCP_EVENTS_MAX_LIMIT)?;
    let response_run_key = req.run_key.clone();
    let page = state
        .service
        .observatory_events(
            req.run_key,
            AgentEventQuery {
                kinds: req.kind.0,
                severity_min: req.severity_min,
                actor_key: req.actor_key,
                trace_id: req.trace_id,
                query: req.query,
                since: req.since,
                until: req.until,
                include_payload,
            },
            req.cursor,
            limit,
            asc,
        )
        .await?;
    Ok(serde_json::to_value(EventPageResponse {
        run_key: response_run_key,
        events: page.items,
        pagination: page.pagination,
        as_of: page.as_of,
        stream_cursor: page.stream_cursor,
    })?)
}

pub(in super::super) async fn tool_repository_runs(
    state: &AppState,
    args: Value,
) -> anyhow::Result<Value> {
    let req: RepositoryRunsInput = action_payload(args, "repository_runs")?;
    validate_statuses(&req.status.0)?;
    let limit = bounded_limit(req.limit, MCP_RUNS_DEFAULT_LIMIT, MCP_RUNS_MAX_LIMIT)?;
    let repository_id = req.repository_id.0;
    state.service.observatory_repository(repository_id).await?;
    let page = state
        .service
        .observatory_runs(
            AgentRunQuery {
                repository_id: Some(repository_id),
                worktree_id: req.worktree_id.map(|id| id.0),
                branch: req.branch,
                statuses: req.status.0,
                tools: req.tool.0,
                host: req.host,
                query: req.query,
                since: req.since,
                until: req.until,
                active_only: req.active_only,
                ..Default::default()
            },
            req.cursor,
            limit,
        )
        .await?;
    Ok(serde_json::to_value(into_run_page(page))?)
}

pub(in super::super) async fn tool_agent_observatory_status(
    state: &AppState,
    args: Value,
) -> anyhow::Result<Value> {
    let _: AgentObservatoryStatusInput = action_payload(args, "agent_observatory_status")?;
    let status = state
        .service
        .observatory_status(&state.observatory_config, state.observatory_stream.status())
        .await?;
    Ok(serde_json::to_value(status)?)
}

#[cfg(test)]
#[path = "agent_observatory_tests.rs"]
mod tests;
