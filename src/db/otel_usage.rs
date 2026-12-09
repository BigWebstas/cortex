//! Token and cost totals from forwarded Claude Code OTLP metrics.

use anyhow::{Context, Result};
use rusqlite::params;
use serde::Serialize;

use super::DbPool;

const COST_METRIC: &str = "claude_code.cost.usage";
const TOKEN_METRIC: &str = "claude_code.token.usage";
/// Most-expensive models returned; the rest only count toward the totals.
const MAX_MODELS: usize = 50;
/// OTLP `AGGREGATION_TEMPORALITY_CUMULATIVE`.
const CUMULATIVE: i64 = 2;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsageTotals {
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    /// Distinct provider sessions that reported a point.
    pub sessions: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageGroup {
    /// A UTC day (`YYYY-MM-DD`) or a model name.
    pub name: String,
    #[serde(flatten)]
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HostModelUsageGroup {
    pub host: String,
    pub model: String,
    #[serde(flatten)]
    pub totals: UsageTotals,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct UsageBreakdown {
    pub totals: UsageTotals,
    /// Newest day first.
    pub by_day: Vec<UsageGroup>,
    /// Highest cost first.
    pub by_model: Vec<UsageGroup>,
    pub models_truncated: bool,
    /// Highest cost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_host: Vec<UsageGroup>,
    /// Highest cost first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_host_model: Vec<HostModelUsageGroup>,
}

/// Cumulative points are converted to increases over the previous point of the
/// same series, including points older than the window. Delta points, which
/// Claude Code sends by default, are summed as they are.
fn query(group: &str) -> String {
    format!(
        "WITH points AS (
             SELECT metric_name, time_unix_nano, ai_session_id,
                    COALESCE(NULLIF(hostname, ''), 'unknown') AS host,
                    COALESCE(json_extract(attributes_json, '$.model'), 'unknown') AS model,
                    json_extract(attributes_json, '$.type') AS kind,
                    CAST(json_extract(value_json, '$.value') AS REAL) AS value,
                    aggregation_temporality AS temporality,
                    LAG(CAST(json_extract(value_json, '$.value') AS REAL)) OVER (
                        PARTITION BY metric_name, resource_json, attributes_json,
                                     start_time_unix_nano
                        ORDER BY time_unix_nano, id
                    ) AS previous
               FROM otel_metric_points
              WHERE metric_name IN ('{COST_METRIC}', '{TOKEN_METRIC}')
                AND time_unix_nano <= ?2
         ), increases AS (
             SELECT *, CASE WHEN temporality = {CUMULATIVE}
                            THEN MAX(value - COALESCE(previous, 0), 0)
                            ELSE value END AS increase
               FROM points WHERE time_unix_nano >= ?1
         )
         SELECT {group} AS name,
                TOTAL(CASE WHEN metric_name = '{COST_METRIC}' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'input' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'output' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'cacheRead' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'cacheCreation' THEN increase END),
                COUNT(DISTINCT ai_session_id)
           FROM increases GROUP BY name"
    )
}

fn host_model_groups(
    conn: &rusqlite::Connection,
    since_nano: i64,
    until_nano: i64,
) -> Result<Vec<HostModelUsageGroup>> {
    let sql = format!(
        "WITH points AS (
             SELECT metric_name, time_unix_nano, ai_session_id,
                    COALESCE(NULLIF(hostname, ''), 'unknown') AS host,
                    COALESCE(json_extract(attributes_json, '$.model'), 'unknown') AS model,
                    json_extract(attributes_json, '$.type') AS kind,
                    CAST(json_extract(value_json, '$.value') AS REAL) AS value,
                    aggregation_temporality AS temporality,
                    LAG(CAST(json_extract(value_json, '$.value') AS REAL)) OVER (
                        PARTITION BY metric_name, resource_json, attributes_json,
                                     start_time_unix_nano
                        ORDER BY time_unix_nano, id
                    ) AS previous
               FROM otel_metric_points
              WHERE metric_name IN ('{COST_METRIC}', '{TOKEN_METRIC}')
                AND time_unix_nano <= ?2
         ), increases AS (
             SELECT *, CASE WHEN temporality = {CUMULATIVE}
                            THEN MAX(value - COALESCE(previous, 0), 0)
                            ELSE value END AS increase
               FROM points WHERE time_unix_nano >= ?1
         )
         SELECT host, model,
                TOTAL(CASE WHEN metric_name = '{COST_METRIC}' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'input' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'output' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'cacheRead' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'cacheCreation' THEN increase END),
                COUNT(DISTINCT ai_session_id)
           FROM increases GROUP BY host, model"
    );
    let mut statement = conn.prepare(&sql)?;
    let rows = statement
        .query_map(params![since_nano, until_nano], |row| {
            let tokens = |index| row.get::<_, f64>(index).map(|value| value.round() as u64);
            Ok(HostModelUsageGroup {
                host: row.get(0)?,
                model: row.get(1)?,
                totals: UsageTotals {
                    cost_usd: row.get(2)?,
                    input_tokens: tokens(3)?,
                    output_tokens: tokens(4)?,
                    cache_read_tokens: tokens(5)?,
                    cache_creation_tokens: tokens(6)?,
                    sessions: row.get::<_, i64>(7)?.max(0) as u64,
                },
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn groups(
    conn: &rusqlite::Connection,
    group: &str,
    since_nano: i64,
    until_nano: i64,
) -> Result<Vec<UsageGroup>> {
    let mut statement = conn.prepare(&query(group))?;
    let rows = statement
        .query_map(params![since_nano, until_nano], |row| {
            // Token counts arrive as non-negative numbers; the cast saturates.
            let tokens = |index| row.get::<_, f64>(index).map(|value| value.round() as u64);
            Ok(UsageGroup {
                name: row.get(0)?,
                totals: UsageTotals {
                    cost_usd: row.get(1)?,
                    input_tokens: tokens(2)?,
                    output_tokens: tokens(3)?,
                    cache_read_tokens: tokens(4)?,
                    cache_creation_tokens: tokens(5)?,
                    sessions: row.get::<_, i64>(6)?.max(0) as u64,
                },
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn claude_usage(pool: &DbPool, since_nano: i64, until_nano: i64) -> Result<UsageBreakdown> {
    let conn = pool.get().context("acquire database connection")?;
    // One snapshot, so the three groupings describe the same points.
    let tx = conn.unchecked_transaction()?;
    let totals = groups(&tx, "'all'", since_nano, until_nano)?
        .pop()
        .map(|group| group.totals)
        .unwrap_or_default();
    let mut by_day = groups(
        &tx,
        "date(time_unix_nano / 1000000000, 'unixepoch')",
        since_nano,
        until_nano,
    )?;
    by_day.sort_by(|a, b| b.name.cmp(&a.name));
    let mut by_model = groups(&tx, "model", since_nano, until_nano)?;
    by_model.sort_by(|a, b| {
        b.totals
            .cost_usd
            .total_cmp(&a.totals.cost_usd)
            .then_with(|| a.name.cmp(&b.name))
    });
    let models_truncated = by_model.len() > MAX_MODELS;
    by_model.truncate(MAX_MODELS);
    let mut by_host = groups(&tx, "host", since_nano, until_nano)?;
    by_host.sort_by(|a, b| {
        b.totals
            .cost_usd
            .total_cmp(&a.totals.cost_usd)
            .then_with(|| a.name.cmp(&b.name))
    });
    let mut by_host_model = host_model_groups(&tx, since_nano, until_nano)?;
    by_host_model.sort_by(|a, b| {
        b.totals
            .cost_usd
            .total_cmp(&a.totals.cost_usd)
            .then_with(|| a.host.cmp(&b.host))
            .then_with(|| a.model.cmp(&b.model))
    });
    by_host_model.truncate(MAX_MODELS * 2);
    Ok(UsageBreakdown {
        totals,
        by_day,
        by_model,
        models_truncated,
        by_host,
        by_host_model,
    })
}
