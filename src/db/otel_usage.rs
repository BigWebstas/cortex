//! Token and cost totals from forwarded Claude Code OTLP metrics.

use std::collections::{HashMap, HashSet};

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

#[derive(Default)]
struct UsageAccumulator {
    cost_usd: f64,
    input_tokens: f64,
    output_tokens: f64,
    cache_read_tokens: f64,
    cache_creation_tokens: f64,
    sessions: HashSet<String>,
}

impl UsageAccumulator {
    fn add(
        &mut self,
        cost_usd: f64,
        input_tokens: f64,
        output_tokens: f64,
        cache_read_tokens: f64,
        cache_creation_tokens: f64,
        session_id: Option<&str>,
    ) {
        self.cost_usd += cost_usd;
        self.input_tokens += input_tokens;
        self.output_tokens += output_tokens;
        self.cache_read_tokens += cache_read_tokens;
        self.cache_creation_tokens += cache_creation_tokens;
        if let Some(sid) = session_id {
            self.sessions.insert(sid.to_string());
        }
    }

    fn finish(self) -> UsageTotals {
        UsageTotals {
            cost_usd: self.cost_usd,
            input_tokens: self.input_tokens.round().max(0.0) as u64,
            output_tokens: self.output_tokens.round().max(0.0) as u64,
            cache_read_tokens: self.cache_read_tokens.round().max(0.0) as u64,
            cache_creation_tokens: self.cache_creation_tokens.round().max(0.0) as u64,
            sessions: self.sessions.len() as u64,
        }
    }
}

/// Cumulative points are converted to increases over the previous point of the
/// same series, including points older than the window. Delta points, which
/// Claude Code sends by default, are summed as they are.
///
/// Runs the window function **once** grouped by `(day, host, model, ai_session_id)`
/// and rolls up all 5 breakdowns in Rust while preserving exact distinct session counts.
pub fn claude_usage(pool: &DbPool, since_nano: i64, until_nano: i64) -> Result<UsageBreakdown> {
    let conn = pool.get().context("acquire database connection")?;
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
         SELECT date(time_unix_nano / 1000000000, 'unixepoch') AS day,
                host,
                model,
                ai_session_id,
                TOTAL(CASE WHEN metric_name = '{COST_METRIC}' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'input' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'output' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'cacheRead' THEN increase END),
                TOTAL(CASE WHEN metric_name = '{TOKEN_METRIC}' AND kind = 'cacheCreation' THEN increase END)
           FROM increases
          GROUP BY day, host, model, ai_session_id"
    );

    let mut total_acc = UsageAccumulator::default();
    let mut day_map: HashMap<String, UsageAccumulator> = HashMap::new();
    let mut model_map: HashMap<String, UsageAccumulator> = HashMap::new();
    let mut host_map: HashMap<String, UsageAccumulator> = HashMap::new();
    let mut host_model_map: HashMap<(String, String), UsageAccumulator> = HashMap::new();

    let mut statement = conn.prepare(&sql)?;
    let rows = statement.query_map(params![since_nano, until_nano], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, f64>(4)?,
            row.get::<_, f64>(5)?,
            row.get::<_, f64>(6)?,
            row.get::<_, f64>(7)?,
            row.get::<_, f64>(8)?,
        ))
    })?;
    for row in rows {
        let (day, host, model, sid, cost, input, output, cache_read, cache_create) = row?;
        let sid_ref = sid.as_deref();
        total_acc.add(cost, input, output, cache_read, cache_create, sid_ref);
        day_map
            .entry(day)
            .or_default()
            .add(cost, input, output, cache_read, cache_create, sid_ref);
        model_map.entry(model.clone()).or_default().add(
            cost,
            input,
            output,
            cache_read,
            cache_create,
            sid_ref,
        );
        host_map.entry(host.clone()).or_default().add(
            cost,
            input,
            output,
            cache_read,
            cache_create,
            sid_ref,
        );
        host_model_map.entry((host, model)).or_default().add(
            cost,
            input,
            output,
            cache_read,
            cache_create,
            sid_ref,
        );
    }

    let totals = total_acc.finish();
    let mut by_day: Vec<UsageGroup> = day_map
        .into_iter()
        .map(|(name, acc)| UsageGroup {
            name,
            totals: acc.finish(),
        })
        .collect();
    by_day.sort_by(|a, b| b.name.cmp(&a.name));

    let mut by_model: Vec<UsageGroup> = model_map
        .into_iter()
        .map(|(name, acc)| UsageGroup {
            name,
            totals: acc.finish(),
        })
        .collect();
    by_model.sort_by(|a, b| {
        b.totals
            .cost_usd
            .total_cmp(&a.totals.cost_usd)
            .then_with(|| a.name.cmp(&b.name))
    });
    let models_truncated = by_model.len() > MAX_MODELS;
    by_model.truncate(MAX_MODELS);

    let mut by_host: Vec<UsageGroup> = host_map
        .into_iter()
        .map(|(name, acc)| UsageGroup {
            name,
            totals: acc.finish(),
        })
        .collect();
    by_host.sort_by(|a, b| {
        b.totals
            .cost_usd
            .total_cmp(&a.totals.cost_usd)
            .then_with(|| a.name.cmp(&b.name))
    });

    let mut by_host_model: Vec<HostModelUsageGroup> = host_model_map
        .into_iter()
        .map(|((host, model), acc)| HostModelUsageGroup {
            host,
            model,
            totals: acc.finish(),
        })
        .collect();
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
