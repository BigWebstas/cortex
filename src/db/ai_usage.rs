//! Token counts that AI tools record per model call in their own transcripts.
//!
//! Claude Code reports usage through OTLP metrics (`otel_usage`). Antigravity
//! has no metrics export, but each model step in its transcript projection
//! carries token counts, which forwarding agents send alongside the step.
//! Antigravity reports no cost, so none is stored or derived here.

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::Serialize;

use super::DbPool;

/// Provider whose usage is read from transcripts.
pub const ANTIGRAVITY: &str = "antigravity";
/// Most-used models returned; the rest only count toward the totals.
const MAX_MODELS: usize = 50;

pub(super) fn install_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS ai_usage_events (
             log_id INTEGER PRIMARY KEY REFERENCES logs(id) ON DELETE CASCADE,
             ai_tool TEXT NOT NULL,
             ai_session_id TEXT,
             timestamp TEXT NOT NULL,
             model TEXT,
             input_tokens INTEGER NOT NULL,
             output_tokens INTEGER NOT NULL,
             cache_read_tokens INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_ai_usage_events_tool_time
             ON ai_usage_events(ai_tool, timestamp);",
    )
}

/// One model call's token counts, tied to the transcript row it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageEventInsert {
    pub log_id: i64,
    pub ai_tool: String,
    pub ai_session_id: Option<String>,
    pub timestamp: String,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
}

/// Stores usage once per transcript row; a replay changes nothing.
pub(crate) fn insert_usage_event_in_tx(
    tx: &rusqlite::Transaction<'_>,
    event: &UsageEventInsert,
) -> Result<usize> {
    // SQLite integers are signed 64-bit; forwarded counts are bounded far below.
    let count = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
    tx.execute(
        "INSERT OR IGNORE INTO ai_usage_events
            (log_id, ai_tool, ai_session_id, timestamp, model,
             input_tokens, output_tokens, cache_read_tokens)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            event.log_id,
            event.ai_tool,
            event.ai_session_id,
            event.timestamp,
            event.model,
            count(event.input_tokens),
            count(event.output_tokens),
            count(event.cache_read_tokens),
        ],
    )
    .context("insert ai usage event")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TokenTotals {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    /// Model calls that reported usage.
    pub requests: u64,
    /// Distinct provider sessions that reported usage.
    pub sessions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TokenGroup {
    /// A UTC day (`YYYY-MM-DD`) or a model name.
    pub name: String,
    #[serde(flatten)]
    pub totals: TokenTotals,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TokenUsageBreakdown {
    pub totals: TokenTotals,
    /// Newest day first.
    pub by_day: Vec<TokenGroup>,
    /// Most tokens first.
    pub by_model: Vec<TokenGroup>,
    pub models_truncated: bool,
}

/// A step that names no model takes the model of its session, since
/// Antigravity names it on only some steps.
fn query(group: &str) -> String {
    format!(
        "WITH session_models AS (
             SELECT ai_session_id, MAX(model) AS model
               FROM ai_usage_events
              WHERE ai_tool = ?1 AND model IS NOT NULL
              GROUP BY ai_session_id
         ), steps AS (
             SELECT e.timestamp, e.ai_session_id, e.input_tokens, e.output_tokens,
                    e.cache_read_tokens,
                    COALESCE(e.model, m.model, 'unknown') AS model
               FROM ai_usage_events e
               LEFT JOIN session_models m ON m.ai_session_id = e.ai_session_id
              WHERE e.ai_tool = ?1 AND e.timestamp >= ?2 AND e.timestamp <= ?3
         )
         SELECT {group} AS name,
                TOTAL(input_tokens), TOTAL(output_tokens), TOTAL(cache_read_tokens),
                COUNT(*), COUNT(DISTINCT ai_session_id)
           FROM steps GROUP BY name"
    )
}

fn groups(conn: &Connection, group: &str, since: &str, until: &str) -> Result<Vec<TokenGroup>> {
    let mut statement = conn.prepare(&query(group))?;
    let rows = statement
        .query_map(params![ANTIGRAVITY, since, until], |row| {
            // Sums of non-negative counts; the float round trip is exact below 2^53.
            let tokens = |index| row.get::<_, f64>(index).map(|value| value.round() as u64);
            let rows = |index| row.get::<_, i64>(index).map(|value| value.max(0) as u64);
            Ok(TokenGroup {
                name: row.get(0)?,
                totals: TokenTotals {
                    input_tokens: tokens(1)?,
                    output_tokens: tokens(2)?,
                    cache_read_tokens: tokens(3)?,
                    requests: rows(4)?,
                    sessions: rows(5)?,
                },
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Totals for steps stamped between `since` and `until` (canonical RFC 3339
/// UTC strings, which sort like the instants they name).
pub fn antigravity_usage(pool: &DbPool, since: &str, until: &str) -> Result<TokenUsageBreakdown> {
    let conn = pool.get().context("acquire database connection")?;
    // One snapshot, so the three groupings describe the same rows.
    let tx = conn.unchecked_transaction()?;
    let totals = groups(&tx, "'all'", since, until)?
        .pop()
        .map(|group| group.totals)
        .unwrap_or_default();
    let mut by_day = groups(&tx, "date(timestamp)", since, until)?;
    by_day.sort_by(|a, b| b.name.cmp(&a.name));
    let mut by_model = groups(&tx, "model", since, until)?;
    let weight = |group: &TokenGroup| {
        group.totals.input_tokens + group.totals.output_tokens + group.totals.cache_read_tokens
    };
    by_model.sort_by(|a, b| weight(b).cmp(&weight(a)).then_with(|| a.name.cmp(&b.name)));
    let models_truncated = by_model.len() > MAX_MODELS;
    by_model.truncate(MAX_MODELS);
    Ok(TokenUsageBreakdown {
        totals,
        by_day,
        by_model,
        models_truncated,
    })
}

#[cfg(test)]
#[path = "ai_usage_tests.rs"]
mod tests;
