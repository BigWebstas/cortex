//! Claude Code usage totals for the REST API and web Usage page.

use chrono::{Duration, SecondsFormat, Utc};
use serde::Serialize;

use super::{CortexService, ServiceError, ServiceResult};
use crate::db::{UsageBreakdown, claude_usage};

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
        let breakdown = self
            .run_db("usage_summary", move |pool| {
                claude_usage(pool, since_nano, until_nano)
            })
            .await?;
        Ok(UsageSummary {
            since: since.to_rfc3339_opts(SecondsFormat::Millis, true),
            until: until.to_rfc3339_opts(SecondsFormat::Millis, true),
            days,
            breakdown,
        })
    }
}
