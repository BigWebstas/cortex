//! Central Agent Observatory privacy and redaction policy (AO-102).
//!
//! Enforces `AgentObservatoryPrivacyConfig` consistently across OTLP ingest,
//! projection, REST, SSE streams, MCP, and CLI outputs while reusing Cortex's
//! secret scrubber (`crate::receiver::enrichment::scrub_ai_message`).

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::app::agent_observatory_detail::RunDetail;
use crate::config::AgentObservatoryPrivacyConfig;
use crate::db::agent_observatory::{
    ObservatoryEventRow, ObservatoryMetricRow, ObservatoryRepositoryRow, ObservatoryRunRow,
    ObservatorySpanRow, ObservatoryWorktreeRow,
};
use crate::receiver::enrichment::scrub_ai_message;

pub const REDACTED: &str = "[REDACTED]";

static EXTRA_SECRET_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        // OpenAI / Stripe style `sk-live-*`, `sk-test-*`, `sk-svcacct-*` keys.
        r"\bsk-(?:live|test|svcacct|proj|ant-api03)-[A-Za-z0-9_\-]{12,}\b",
        // Standalone `Bearer <token>` values without an `Authorization:` prefix.
        r"(?i)\bBearer\s+[A-Za-z0-9._+/=\-]{8,}",
        // Space-delimited CLI credential flags (`--token <secret>`, `--api-key <secret>`).
        r"(?i)(--(?:token|api-key|secret|password|bearer)\s+)[^\s'\x22,;]+",
    ]
    .into_iter()
    .map(|p| Regex::new(p).expect("static observatory secret pattern"))
    .collect()
});

/// Scrub secret tokens/credentials from any retained text using Cortex's
/// shared AI-message secret scrubber plus Observatory CLI/token patterns.
pub fn scrub_text(value: &str) -> String {
    let mut scrubbed = scrub_ai_message(value, None);
    for (idx, re) in EXTRA_SECRET_PATTERNS.iter().enumerate() {
        let replacement = if idx == 2 { "${1}[REDACTED]" } else { REDACTED };
        if let std::borrow::Cow::Owned(next) = re.replace_all(&scrubbed, replacement) {
            scrubbed = next;
        }
    }
    scrubbed
}

/// Deterministically hash an email address (lowercase, trimmed) as `sha256:<hex>`.
pub fn hash_email_str(raw: &str) -> String {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return REDACTED.to_string();
    }
    format!("sha256:{:x}", Sha256::digest(normalized.as_bytes()))
}

pub fn is_prompt_content_key(key: &str) -> bool {
    matches!(
        key,
        "gen_ai.input.messages"
            | "gen_ai.output.messages"
            | "gen_ai.system_instructions"
            | "gen_ai.prompt"
            | "gen_ai.completion"
            | "gen_ai.prompt.template"
            | "llm.prompts"
            | "llm.completions"
            | "prompt"
            | "prompt_content"
            | "user_prompt"
            | "system_prompt"
            | "completion"
    ) || key.starts_with("gen_ai.prompt.variable.")
}

pub fn is_tool_content_key(key: &str) -> bool {
    matches!(
        key,
        "gen_ai.tool.call.arguments"
            | "gen_ai.tool.call.result"
            | "gen_ai.tool.definitions"
            | "tool_arguments"
            | "tool_result"
            | "tool_input"
            | "tool_output"
            | "tool_payload"
    )
}

pub fn is_command_content_key(key: &str) -> bool {
    matches!(
        key,
        "process.command" | "process.command_line" | "shell.command" | "command" | "cmd" | "argv"
    )
}

pub fn is_path_key(key: &str) -> bool {
    key.ends_with(".path")
        || key.ends_with("_path")
        || matches!(
            key,
            "session.cwd"
                | "codebase.root_path"
                | "project.path"
                | "cwd"
                | "working_directory"
                | "project"
                | "changed_paths"
        )
}

pub fn is_email_key(key: &str) -> bool {
    key == "email" || key.ends_with(".email") || key.ends_with("_email")
}

pub fn is_user_identity_key(key: &str) -> bool {
    matches!(
        key,
        "user.id"
            | "user.name"
            | "user.full_name"
            | "user.email"
            | "enduser.id"
            | "enduser.role"
            | "enduser.scope"
            | "user_id"
            | "username"
            | "author"
            | "author_name"
            | "committer_name"
    )
}

/// Apply privacy policy and secret scrubbing recursively to any JSON payload.
pub fn sanitize_json_value(value: Value, privacy: &AgentObservatoryPrivacyConfig) -> Value {
    match value {
        Value::String(text) => Value::String(scrub_text(&text)),
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| sanitize_json_value(item, privacy))
                .collect(),
        ),
        Value::Object(map) => Value::Object(sanitize_json_object(map, privacy)),
        other => other,
    }
}

fn sanitize_json_object(
    map: Map<String, Value>,
    privacy: &AgentObservatoryPrivacyConfig,
) -> Map<String, Value> {
    let mut out = Map::with_capacity(map.len());
    for (key, value) in map {
        let normalized = key.to_ascii_lowercase();
        let next = if (is_prompt_content_key(&normalized) && !privacy.include_prompt_content)
            || (is_tool_content_key(&normalized) && !privacy.include_tool_content)
            || (is_command_content_key(&normalized) && !privacy.include_command_content)
            || (is_path_key(&normalized) && !privacy.include_paths)
        {
            Value::String(REDACTED.to_string())
        } else if is_email_key(&normalized) && privacy.hash_email {
            match value {
                Value::String(raw) => Value::String(hash_email_str(&raw)),
                _ => Value::String(REDACTED.to_string()),
            }
        } else if is_user_identity_key(&normalized) && !privacy.include_user_identity {
            Value::String(REDACTED.to_string())
        } else {
            sanitize_json_value(value, privacy)
        };
        out.insert(key, next);
    }
    out
}

/// Sanitize a JSON-encoded string according to `privacy`, falling back to
/// secret-scrubbed text if the input is not valid JSON.
pub fn sanitize_json_str(raw: &str, privacy: &AgentObservatoryPrivacyConfig) -> String {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => sanitize_json_value(value, privacy).to_string(),
        Err(_) => scrub_text(raw),
    }
}

pub fn apply_to_repository_row(
    row: &mut ObservatoryRepositoryRow,
    privacy: &AgentObservatoryPrivacyConfig,
) {
    if !privacy.include_paths {
        row.primary_path = REDACTED.to_string();
    } else {
        row.primary_path = scrub_text(&row.primary_path);
    }
    row.name = scrub_text(&row.name);
}

pub fn apply_to_worktree_row(
    row: &mut ObservatoryWorktreeRow,
    privacy: &AgentObservatoryPrivacyConfig,
) {
    if !privacy.include_paths {
        row.path = REDACTED.to_string();
    } else {
        row.path = scrub_text(&row.path);
    }
}

pub fn apply_to_run_row(row: &mut ObservatoryRunRow, privacy: &AgentObservatoryPrivacyConfig) {
    row.status_reason = scrub_text(&row.status_reason);
    if let Some(path) = row.transcript_path.as_mut() {
        if !privacy.include_paths {
            *path = REDACTED.to_string();
        } else {
            *path = scrub_text(path);
        }
    }
    row.freshness_json = sanitize_json_str(&row.freshness_json, privacy);
}

pub fn apply_to_run_detail(detail: &mut RunDetail, privacy: &AgentObservatoryPrivacyConfig) {
    apply_to_run_row(&mut detail.run, privacy);
    for actor in &mut detail.actors {
        if let Some(name) = actor.display_name.as_mut() {
            if is_likely_personal_identity(name) {
                if privacy.hash_email {
                    *name = hash_email_str(name);
                } else if !privacy.include_user_identity {
                    *name = REDACTED.to_string();
                } else {
                    *name = scrub_text(name);
                }
            } else {
                *name = scrub_text(name);
            }
        }
    }
    for evidence in &mut detail.worktree_evidence {
        if let Some(path) = evidence.detail.as_mut() {
            if !privacy.include_paths {
                *path = REDACTED.to_string();
            } else {
                *path = scrub_text(path);
            }
        }
    }
    if let Some(commit) = detail.commit_summary.as_mut() {
        commit.subject = scrub_text(&commit.subject);
        if let Some(author) = commit.author_name.as_mut() {
            if !privacy.include_user_identity {
                *author = REDACTED.to_string();
            } else {
                *author = scrub_text(author);
            }
        }
        if !privacy.include_paths {
            commit.changed_paths = commit
                .changed_paths
                .iter()
                .map(|_| REDACTED.to_string())
                .collect();
        }
    }
}

fn is_likely_personal_identity(name: &str) -> bool {
    name.contains('@')
}

pub fn apply_to_event_row(row: &mut ObservatoryEventRow, privacy: &AgentObservatoryPrivacyConfig) {
    if (row.kind == "command" || row.kind == "shell_history") && !privacy.include_command_content {
        row.title = REDACTED.to_string();
        row.summary = REDACTED.to_string();
    } else {
        row.title = scrub_text(&row.title);
        row.summary = scrub_text(&row.summary);
    }
    if let Some(payload) = row.payload_json.as_mut() {
        *payload = sanitize_json_str(payload, privacy);
    }
}

pub fn apply_to_span_row(row: &mut ObservatorySpanRow, privacy: &AgentObservatoryPrivacyConfig) {
    row.name = scrub_text(&row.name);
    if let Some(msg) = row.status_message.as_mut() {
        *msg = scrub_text(msg);
    }
    row.attributes_json = sanitize_json_str(&row.attributes_json, privacy);
}

pub fn apply_to_metric_row(
    row: &mut ObservatoryMetricRow,
    privacy: &AgentObservatoryPrivacyConfig,
) {
    row.description = scrub_text(&row.description);
    row.attributes_json = sanitize_json_str(&row.attributes_json, privacy);
    row.exemplars_json = sanitize_json_str(&row.exemplars_json, privacy);
}

#[cfg(test)]
#[path = "privacy_tests.rs"]
mod tests;
