//! Token counts that AI tools record per model call in their own transcripts.
//!
//! Claude Code reports usage through OTLP metrics (`otel_usage`). Antigravity
//! has no metrics export, but each model step in its transcript projection
//! carries token counts, which forwarding agents send alongside the step.
//! Antigravity reports no cost, so none is stored or derived here.

use std::collections::{HashMap, HashSet};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HostModelTokenGroup {
    pub host: String,
    pub model: String,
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
    /// Most tokens first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_host: Vec<TokenGroup>,
    /// Most tokens first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_host_model: Vec<HostModelTokenGroup>,
}

#[derive(Default)]
struct TokenAccumulator {
    input_tokens: f64,
    output_tokens: f64,
    cache_read_tokens: f64,
    requests: u64,
    sessions: HashSet<String>,
}

impl TokenAccumulator {
    fn add(
        &mut self,
        input_tokens: f64,
        output_tokens: f64,
        cache_read_tokens: f64,
        requests: u64,
        session_id: Option<&str>,
    ) {
        self.input_tokens += input_tokens;
        self.output_tokens += output_tokens;
        self.cache_read_tokens += cache_read_tokens;
        self.requests += requests;
        if let Some(sid) = session_id {
            self.sessions.insert(sid.to_string());
        }
    }

    fn finish(self) -> TokenTotals {
        TokenTotals {
            input_tokens: self.input_tokens.round().max(0.0) as u64,
            output_tokens: self.output_tokens.round().max(0.0) as u64,
            cache_read_tokens: self.cache_read_tokens.round().max(0.0) as u64,
            requests: self.requests,
            sessions: self.sessions.len() as u64,
        }
    }
}

/// Totals for steps stamped between `since` and `until` (canonical RFC 3339
/// UTC strings, which sort like the instants they name).
pub fn antigravity_usage(pool: &DbPool, since: &str, until: &str) -> Result<TokenUsageBreakdown> {
    provider_token_usage(pool, ANTIGRAVITY, since, until)
}

/// Single-pass aggregation grouped by `(day, host, model, ai_session_id)` and
/// folded into totals/day/model/host/host×model in Rust with exact distinct
/// session counts.
pub fn provider_token_usage(
    pool: &DbPool,
    ai_tool: &str,
    since: &str,
    until: &str,
) -> Result<TokenUsageBreakdown> {
    let conn = pool.get().context("acquire database connection")?;
    let mut statement = conn.prepare(
        "WITH session_models AS (
             SELECT ai_session_id, MAX(model) AS model
               FROM ai_usage_events
              WHERE ai_tool = ?1 AND model IS NOT NULL
              GROUP BY ai_session_id
         ), steps AS (
             SELECT e.timestamp, e.ai_session_id, e.input_tokens, e.output_tokens,
                    e.cache_read_tokens,
                    COALESCE(NULLIF(l.hostname, ''), 'unknown') AS host,
                    COALESCE(e.model, m.model, 'unknown') AS model
               FROM ai_usage_events e
               LEFT JOIN logs l ON l.id = e.log_id
               LEFT JOIN session_models m ON m.ai_session_id = e.ai_session_id
              WHERE e.ai_tool = ?1 AND e.timestamp >= ?2 AND e.timestamp <= ?3
         )
         SELECT date(timestamp) AS day,
                host,
                model,
                ai_session_id,
                TOTAL(input_tokens),
                TOTAL(output_tokens),
                TOTAL(cache_read_tokens),
                COUNT(*)
           FROM steps
          GROUP BY day, host, model, ai_session_id",
    )?;

    let mut total_acc = TokenAccumulator::default();
    let mut day_map: HashMap<String, TokenAccumulator> = HashMap::new();
    let mut model_map: HashMap<String, TokenAccumulator> = HashMap::new();
    let mut host_map: HashMap<String, TokenAccumulator> = HashMap::new();
    let mut host_model_map: HashMap<(String, String), TokenAccumulator> = HashMap::new();

    let rows = statement.query_map(params![ai_tool, since, until], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, f64>(4)?,
            row.get::<_, f64>(5)?,
            row.get::<_, f64>(6)?,
            row.get::<_, i64>(7)?.max(0) as u64,
        ))
    })?;
    for row in rows {
        let (day, host, model, sid, input, output, cache_read, requests) = row?;
        let sid_ref = sid.as_deref();
        total_acc.add(input, output, cache_read, requests, sid_ref);
        day_map
            .entry(day)
            .or_default()
            .add(input, output, cache_read, requests, sid_ref);
        model_map
            .entry(model.clone())
            .or_default()
            .add(input, output, cache_read, requests, sid_ref);
        host_map
            .entry(host.clone())
            .or_default()
            .add(input, output, cache_read, requests, sid_ref);
        host_model_map
            .entry((host, model))
            .or_default()
            .add(input, output, cache_read, requests, sid_ref);
    }

    let totals = total_acc.finish();
    let mut by_day: Vec<TokenGroup> = day_map
        .into_iter()
        .map(|(name, acc)| TokenGroup {
            name,
            totals: acc.finish(),
        })
        .collect();
    by_day.sort_by(|a, b| b.name.cmp(&a.name));

    let weight = |totals: &TokenTotals| {
        totals.input_tokens + totals.output_tokens + totals.cache_read_tokens
    };
    let mut by_model: Vec<TokenGroup> = model_map
        .into_iter()
        .map(|(name, acc)| TokenGroup {
            name,
            totals: acc.finish(),
        })
        .collect();
    by_model.sort_by(|a, b| {
        weight(&b.totals)
            .cmp(&weight(&a.totals))
            .then_with(|| a.name.cmp(&b.name))
    });
    let models_truncated = by_model.len() > MAX_MODELS;
    by_model.truncate(MAX_MODELS);

    let mut by_host: Vec<TokenGroup> = host_map
        .into_iter()
        .map(|(name, acc)| TokenGroup {
            name,
            totals: acc.finish(),
        })
        .collect();
    by_host.sort_by(|a, b| {
        weight(&b.totals)
            .cmp(&weight(&a.totals))
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut by_host_model: Vec<HostModelTokenGroup> = host_model_map
        .into_iter()
        .map(|((host, model), acc)| HostModelTokenGroup {
            host,
            model,
            totals: acc.finish(),
        })
        .collect();
    by_host_model.sort_by(|a, b| {
        weight(&b.totals)
            .cmp(&weight(&a.totals))
            .then_with(|| a.host.cmp(&b.host))
            .then_with(|| a.model.cmp(&b.model))
    });
    by_host_model.truncate(MAX_MODELS * 2);

    Ok(TokenUsageBreakdown {
        totals,
        by_day,
        by_model,
        models_truncated,
        by_host,
        by_host_model,
    })
}

#[cfg(test)]
#[path = "ai_usage_tests.rs"]
mod tests;
