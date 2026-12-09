//! Usage totals, host/model breakdowns, pricing estimates, and cross-provider
//! comparisons for the REST API (`GET /api/usage`) and web Usage page.

use std::collections::BTreeMap;

use chrono::{Duration, SecondsFormat, Utc};
use serde::Serialize;

use super::usage_pricing::estimate_cost_usd;
use super::{CortexService, ServiceError, ServiceResult};
use crate::db::{
    TokenUsageBreakdown, UsageBreakdown, antigravity_usage, claude_usage, provider_token_usage,
};
use crate::scanner::providers::{self, Provider};

pub const DEFAULT_USAGE_DAYS: u32 = 7;
/// Matches the default metric retention.
pub const MAX_USAGE_DAYS: u32 = 30;

#[derive(Debug, Clone, Serialize)]
pub struct ProviderUsageRow {
    pub name: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub requests: Option<u64>,
    pub sessions: u64,
    pub cost_usd: Option<f64>,
    /// `"reported" | "estimated" | "partial_estimate" | "unknown"`
    pub cost_basis: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderHostModelRow {
    pub host: String,
    pub model: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub requests: Option<u64>,
    pub sessions: u64,
    pub cost_usd: Option<f64>,
    pub cost_basis: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderUsageOverview {
    pub provider: String,
    pub label: String,
    pub has_data: bool,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub requests: Option<u64>,
    pub sessions: u64,
    pub cost_usd: Option<f64>,
    /// `"reported" | "estimated" | "partial_estimate" | "unknown"`
    pub cost_basis: String,
    pub by_day: Vec<ProviderUsageRow>,
    pub by_model: Vec<ProviderUsageRow>,
    pub by_host: Vec<ProviderUsageRow>,
    pub by_host_model: Vec<ProviderHostModelRow>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageSummary {
    pub since: String,
    pub until: String,
    pub days: u32,
    #[serde(flatten)]
    pub breakdown: UsageBreakdown,
    /// Token counts from Antigravity transcripts; preserved for compatibility.
    pub antigravity: TokenUsageBreakdown,
    /// Cross-provider comparison with host/model breakdowns and cost estimates.
    pub providers: Vec<ProviderUsageOverview>,
}

impl CortexService {
    /// Totals for the trailing `days` * 24 hours; days are grouped in UTC.
    pub async fn usage_summary(&self, days: Option<u32>) -> ServiceResult<UsageSummary> {
        let days = days.unwrap_or(DEFAULT_USAGE_DAYS);
        if !(1..=MAX_USAGE_DAYS).contains(&days) {
            return Err(ServiceError::InvalidInput(format!(
                "days must be between 1 and {MAX_USAGE_DAYS}"
            )));
        }
        let until = Utc::now();
        let since = until - Duration::days(i64::from(days));
        let (since_nano, until_nano) = since
            .timestamp_nanos_opt()
            .zip(until.timestamp_nanos_opt())
            .ok_or_else(|| ServiceError::InvalidInput("clock out of range".into()))?;
        let since_text = since.to_rfc3339_opts(SecondsFormat::Millis, true);
        let until_text = until.to_rfc3339_opts(SecondsFormat::Millis, true);
        let (since_query, until_query) = (since_text.clone(), until_text.clone());

        let (breakdown, antigravity, extra_providers) = self
            .run_db("usage_summary", move |pool| {
                let claude = claude_usage(pool, since_nano, until_nano)?;
                let agy = antigravity_usage(pool, &since_query, &until_query)?;
                let mut extras: Vec<(Provider, TokenUsageBreakdown)> = Vec::new();
                for def in providers::definitions() {
                    if matches!(def.provider, Provider::Claude | Provider::Antigravity) {
                        continue;
                    }
                    let usage =
                        provider_token_usage(pool, def.canonical_name, &since_query, &until_query)?;
                    extras.push((def.provider, usage));
                }
                Ok((claude, agy, extras))
            })
            .await?;

        let mut provider_overviews = Vec::with_capacity(4);
        for def in providers::definitions() {
            match def.provider {
                Provider::Claude => provider_overviews.push(claude_overview(&breakdown)),
                Provider::Antigravity => {
                    provider_overviews.push(token_overview(Provider::Antigravity, &antigravity))
                }
                other => {
                    if let Some((_, found)) = extra_providers.iter().find(|(p, _)| *p == other) {
                        provider_overviews.push(token_overview(other, found));
                    }
                }
            }
        }

        Ok(UsageSummary {
            since: since_text,
            until: until_text,
            days,
            breakdown,
            antigravity,
            providers: provider_overviews,
        })
    }
}

fn provider_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Gemini => "Gemini",
        Provider::Antigravity => "Antigravity",
    }
}

fn claude_overview(data: &UsageBreakdown) -> ProviderUsageOverview {
    let has_data = !data.by_day.is_empty()
        || data.totals.input_tokens > 0
        || data.totals.output_tokens > 0
        || data.totals.cost_usd > 0.0;
    let map_group = |group: &crate::db::UsageGroup| ProviderUsageRow {
        name: group.name.clone(),
        input_tokens: group.totals.input_tokens,
        output_tokens: group.totals.output_tokens,
        cache_read_tokens: group.totals.cache_read_tokens,
        cache_creation_tokens: group.totals.cache_creation_tokens,
        requests: None,
        sessions: group.totals.sessions,
        cost_usd: Some(group.totals.cost_usd),
        cost_basis: "reported".to_string(),
    };
    ProviderUsageOverview {
        provider: Provider::Claude.canonical_name().to_string(),
        label: provider_label(Provider::Claude).to_string(),
        has_data,
        input_tokens: data.totals.input_tokens,
        output_tokens: data.totals.output_tokens,
        cache_read_tokens: data.totals.cache_read_tokens,
        cache_creation_tokens: data.totals.cache_creation_tokens,
        requests: None,
        sessions: data.totals.sessions,
        cost_usd: has_data.then_some(data.totals.cost_usd),
        cost_basis: if has_data { "reported" } else { "unknown" }.to_string(),
        by_day: data.by_day.iter().map(map_group).collect(),
        by_model: data.by_model.iter().map(map_group).collect(),
        by_host: data.by_host.iter().map(map_group).collect(),
        by_host_model: data
            .by_host_model
            .iter()
            .map(|row| ProviderHostModelRow {
                host: row.host.clone(),
                model: row.model.clone(),
                input_tokens: row.totals.input_tokens,
                output_tokens: row.totals.output_tokens,
                cache_read_tokens: row.totals.cache_read_tokens,
                cache_creation_tokens: row.totals.cache_creation_tokens,
                requests: None,
                sessions: row.totals.sessions,
                cost_usd: Some(row.totals.cost_usd),
                cost_basis: "reported".to_string(),
            })
            .collect(),
    }
}

fn token_overview(provider: Provider, data: &TokenUsageBreakdown) -> ProviderUsageOverview {
    let has_data = !data.by_day.is_empty()
        || data.totals.requests > 0
        || data.totals.input_tokens > 0
        || data.totals.output_tokens > 0;

    let mut total_estimated = 0.0f64;
    let mut priced_models = 0usize;
    let mut unpriced_models = 0usize;
    let by_model: Vec<ProviderUsageRow> = data
        .by_model
        .iter()
        .map(|group| {
            let est = estimate_cost_usd(
                &group.name,
                group.totals.input_tokens,
                group.totals.output_tokens,
                group.totals.cache_read_tokens,
                0,
            );
            if let Some(cost) = est {
                total_estimated += cost;
                priced_models += 1;
            } else {
                unpriced_models += 1;
            }
            ProviderUsageRow {
                name: group.name.clone(),
                input_tokens: group.totals.input_tokens,
                output_tokens: group.totals.output_tokens,
                cache_read_tokens: group.totals.cache_read_tokens,
                cache_creation_tokens: 0,
                requests: Some(group.totals.requests),
                sessions: group.totals.sessions,
                cost_usd: est,
                cost_basis: if est.is_some() {
                    "estimated"
                } else {
                    "unknown"
                }
                .to_string(),
            }
        })
        .collect();

    // Aggregate per-host estimates from host×model pairs so host totals reflect
    // each model's known pricing rather than guessing a single model rate.
    let mut host_costs: BTreeMap<String, (f64, usize, usize)> = BTreeMap::new();
    let by_host_model: Vec<ProviderHostModelRow> = data
        .by_host_model
        .iter()
        .map(|row| {
            let est = estimate_cost_usd(
                &row.model,
                row.totals.input_tokens,
                row.totals.output_tokens,
                row.totals.cache_read_tokens,
                0,
            );
            let entry = host_costs.entry(row.host.clone()).or_insert((0.0, 0, 0));
            if let Some(cost) = est {
                entry.0 += cost;
                entry.1 += 1;
            } else {
                entry.2 += 1;
            }
            ProviderHostModelRow {
                host: row.host.clone(),
                model: row.model.clone(),
                input_tokens: row.totals.input_tokens,
                output_tokens: row.totals.output_tokens,
                cache_read_tokens: row.totals.cache_read_tokens,
                cache_creation_tokens: 0,
                requests: Some(row.totals.requests),
                sessions: row.totals.sessions,
                cost_usd: est,
                cost_basis: if est.is_some() {
                    "estimated"
                } else {
                    "unknown"
                }
                .to_string(),
            }
        })
        .collect();

    let by_host: Vec<ProviderUsageRow> = data
        .by_host
        .iter()
        .map(|group| {
            let (cost_usd, cost_basis) = match host_costs.get(&group.name) {
                Some(&(sum, priced, unpriced)) if priced > 0 && unpriced == 0 => {
                    (Some(sum), "estimated")
                }
                Some(&(sum, priced, _)) if priced > 0 => (Some(sum), "partial_estimate"),
                _ => (None, "unknown"),
            };
            ProviderUsageRow {
                name: group.name.clone(),
                input_tokens: group.totals.input_tokens,
                output_tokens: group.totals.output_tokens,
                cache_read_tokens: group.totals.cache_read_tokens,
                cache_creation_tokens: 0,
                requests: Some(group.totals.requests),
                sessions: group.totals.sessions,
                cost_usd,
                cost_basis: cost_basis.to_string(),
            }
        })
        .collect();

    let by_day: Vec<ProviderUsageRow> = data
        .by_day
        .iter()
        .map(|group| ProviderUsageRow {
            name: group.name.clone(),
            input_tokens: group.totals.input_tokens,
            output_tokens: group.totals.output_tokens,
            cache_read_tokens: group.totals.cache_read_tokens,
            cache_creation_tokens: 0,
            requests: Some(group.totals.requests),
            sessions: group.totals.sessions,
            cost_usd: None,
            cost_basis: "unknown".to_string(),
        })
        .collect();

    let (cost_usd, cost_basis) = if !has_data || priced_models == 0 {
        (None, "unknown")
    } else if unpriced_models == 0 {
        (Some(total_estimated), "estimated")
    } else {
        (Some(total_estimated), "partial_estimate")
    };

    ProviderUsageOverview {
        provider: provider.canonical_name().to_string(),
        label: provider_label(provider).to_string(),
        has_data,
        input_tokens: data.totals.input_tokens,
        output_tokens: data.totals.output_tokens,
        cache_read_tokens: data.totals.cache_read_tokens,
        cache_creation_tokens: 0,
        requests: Some(data.totals.requests),
        sessions: data.totals.sessions,
        cost_usd,
        cost_basis: cost_basis.to_string(),
        by_day,
        by_model,
        by_host,
        by_host_model,
    }
}
