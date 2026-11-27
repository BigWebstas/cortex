//! Exact JSON Schema definitions and MCP caps for Agent Observatory read actions.

use serde_json::{Value, json};

use crate::db::agent_observatory::{AgentEventKind, RunStatus};

/// Default and maximum MCP page sizes (intentionally lower than REST).
pub(super) const MCP_RUNS_DEFAULT_LIMIT: usize = 25;
pub(super) const MCP_RUNS_MAX_LIMIT: usize = 50;
pub(super) const MCP_EVENTS_DEFAULT_LIMIT: usize = 50;
pub(super) const MCP_EVENTS_MAX_LIMIT: usize = 100;

pub(super) const AGENT_RUNS_ALLOWED: &[&str] = &[
    "repository_id",
    "worktree_id",
    "branch",
    "status",
    "tool",
    "host",
    "query",
    "since",
    "until",
    "active_only",
    "cursor",
    "limit",
];

pub(super) const AGENT_RUN_ALLOWED: &[&str] = &["run_key"];
pub(super) const AGENT_RUN_REQUIRED: &[&str] = &["run_key"];

pub(super) const AGENT_RUN_EVENTS_ALLOWED: &[&str] = &[
    "run_key",
    "kind",
    "severity_min",
    "actor_key",
    "trace_id",
    "query",
    "since",
    "until",
    "include",
    "order",
    "cursor",
    "limit",
];
pub(super) const AGENT_RUN_EVENTS_REQUIRED: &[&str] = &["run_key"];

pub(super) const REPOSITORY_RUNS_ALLOWED: &[&str] = AGENT_RUNS_ALLOWED;
pub(super) const REPOSITORY_RUNS_REQUIRED: &[&str] = &["repository_id"];

pub(super) const AGENT_OBSERVATORY_STATUS_ALLOWED: &[&str] = &[];

fn is_observatory_action(action: &str) -> bool {
    matches!(
        action,
        "agent_runs"
            | "agent_run"
            | "agent_run_events"
            | "repository_runs"
            | "agent_observatory_status"
    )
}

fn id_schema(description: &str) -> Value {
    json!({
        "oneOf": [
            { "type": "integer", "minimum": 1 },
            { "type": "string", "pattern": "^[1-9][0-9]*$" }
        ],
        "description": description
    })
}

pub(super) fn exact_property_schema(action: &str, field: &str) -> Option<Value> {
    if !is_observatory_action(action) {
        return None;
    }

    let run_statuses: Vec<&str> = RunStatus::ALL
        .iter()
        .copied()
        .map(RunStatus::as_str)
        .collect();
    let event_kinds: Vec<&str> = AgentEventKind::ALL
        .iter()
        .copied()
        .map(AgentEventKind::as_str)
        .collect();

    Some(match field {
        "repository_id" => id_schema("Durable Agent Observatory repository identifier."),
        "worktree_id" => id_schema("Durable Agent Observatory worktree identifier."),
        "run_key" => json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 1024,
            "description": "Durable Agent Observatory run key."
        }),
        "branch" => json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 512,
            "description": "Exact Git branch filter."
        }),
        "status" => json!({
            "oneOf": [
                {
                    "type": "array",
                    "maxItems": 32,
                    "items": { "type": "string", "enum": run_statuses }
                },
                { "type": "string", "enum": run_statuses }
            ],
            "description": "Filter runs by one or more lifecycle statuses."
        }),
        "tool" => json!({
            "oneOf": [
                {
                    "type": "array",
                    "maxItems": 32,
                    "items": { "type": "string", "minLength": 1, "maxLength": 128 }
                },
                { "type": "string", "minLength": 1, "maxLength": 128 }
            ],
            "description": "Filter runs by one or more normalized tool identifiers."
        }),
        "host" => json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 255,
            "description": "Exact hostname filter."
        }),
        "query" => json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 512,
            "description": "Substring search filter."
        }),
        "since" => json!({
            "type": "string",
            "format": "date-time",
            "description": "Inclusive RFC3339 lower bound timestamp."
        }),
        "until" => json!({
            "type": "string",
            "format": "date-time",
            "description": "Inclusive RFC3339 upper bound timestamp."
        }),
        "active_only" => json!({
            "type": "boolean",
            "default": false,
            "description": "When true, return only non-terminal active runs."
        }),
        "cursor" => json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 2048,
            "description": "Opaque pagination cursor returned by a prior page."
        }),
        "limit" => match action {
            "agent_run_events" => json!({
                "type": "integer",
                "minimum": 1,
                "maximum": MCP_EVENTS_MAX_LIMIT,
                "default": MCP_EVENTS_DEFAULT_LIMIT,
                "description": format!(
                    "Maximum events to return per MCP page (default {MCP_EVENTS_DEFAULT_LIMIT}, MCP cap {MCP_EVENTS_MAX_LIMIT}; responses report pagination.truncated when capped)."
                )
            }),
            _ => json!({
                "type": "integer",
                "minimum": 1,
                "maximum": MCP_RUNS_MAX_LIMIT,
                "default": MCP_RUNS_DEFAULT_LIMIT,
                "description": format!(
                    "Maximum runs to return per MCP page (default {MCP_RUNS_DEFAULT_LIMIT}, MCP cap {MCP_RUNS_MAX_LIMIT}; responses report pagination.truncated when capped)."
                )
            }),
        },
        "kind" => json!({
            "oneOf": [
                {
                    "type": "array",
                    "maxItems": 32,
                    "items": { "type": "string", "enum": event_kinds }
                },
                { "type": "string", "enum": event_kinds }
            ],
            "description": "Filter events by one or more canonical Agent Observatory event kinds."
        }),
        "severity_min" => json!({
            "type": "integer",
            "minimum": 0,
            "maximum": 7,
            "description": "Numeric syslog severity ceiling (0=emerg .. 7=debug)."
        }),
        "actor_key" => json!({
            "type": "string",
            "minLength": 1,
            "maxLength": 512,
            "description": "Exact actor key filter."
        }),
        "trace_id" => json!({
            "type": "string",
            "pattern": "^[0-9a-f]{32}$",
            "description": "32-character lowercase hexadecimal OpenTelemetry trace ID."
        }),
        "include" => json!({
            "type": "string",
            "enum": ["payload"],
            "description": "Optional extra event fields to include ('payload')."
        }),
        "order" => json!({
            "type": "string",
            "enum": ["asc", "desc"],
            "default": "desc",
            "description": "Chronological ordering of events ('desc' default, or 'asc')."
        }),
        _ => return None,
    })
}
