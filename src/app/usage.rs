//! Claude Code and Antigravity usage totals for the REST API and web Usage page.

use chrono::{Duration, SecondsFormat, Utc};
use serde::Serialize;

use super::{CortexService, ServiceError, ServiceResult};
use crate::db::{TokenUsageBreakdown, UsageBreakdown, antigravity_usage, claude_usage};

pub const DEFAULT_USAGE_DAYS: u32 = 7;
/// Matches the default metric retention.
pub const MAX_USAGE_DAYS: u32 = 30;

#[derive(Debug, Clone, Serialize)]
pub struct UsageSummary {
    pub since: String,
    pub until: String,
    pub days: u32,
    #[serde(flatten)]
    pub breakdown: UsageBreakdown,
    /// Token counts from Antigravity transcripts; it reports no cost.
    pub antigravity: TokenUsageBreakdown,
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
        let (breakdown, antigravity) = self
            .run_db("usage_summary", move |pool| {
                Ok((
                    claude_usage(pool, since_nano, until_nano)?,
                    antigravity_usage(pool, &since_query, &until_query)?,
                ))
            })
            .await?;
        Ok(UsageSummary {
            since: since_text,
            until: until_text,
            days,
            breakdown,
            antigravity,
        })
    }
}
