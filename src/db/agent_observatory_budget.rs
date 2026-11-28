//! Agent Observatory storage-budget classification, table-group byte/row
//! estimates, and detail-write blocking decisions (AO-098).
//!
//! Observatory detail tables (`agent_stream_outbox`, `otel_metric_points`,
//! `otel_spans`, `agent_run_events`, `repository_observations`) are budgeted
//! independently of canonical log ingest so detail pressure blocks or degrades
//! OTLP signals and projector detail writes without blocking canonical syslog
//! or OTLP `/v1/logs` ingest.

use anyhow::{Context, Result};
use rusqlite::TransactionBehavior;
use serde::{Deserialize, Serialize};

use crate::config::StorageConfig;

use super::models::{StorageBudgetState, StorageEnforcementOutcome};
use super::pool::DbPool;

/// Fraction denominator of `StorageConfig::max_db_size_mb` reserved as the
/// soft detail budget for Agent Observatory detail tables (1/4 = 25%).
pub const OBSERVATORY_DETAIL_BUDGET_DIVISOR: u64 = 4;

/// Conservative fixed per-row SQLite B-tree/index overhead in bytes added to
/// variable-length column payload bytes so empty/short rows still account for
/// index and header storage.
const ROW_OVERHEAD_BYTES: u64 = 96;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryTableGroupEstimate {
    pub group: String,
    /// `"detail"` (budgeted/blockable) or `"summary"` (topology/run headers).
    pub classification: String,
    pub row_count: u64,
    pub estimated_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryStorageEstimate {
    pub groups: Vec<ObservatoryTableGroupEstimate>,
    pub detail_rows: u64,
    pub detail_bytes: u64,
    pub summary_rows: u64,
    pub summary_bytes: u64,
    pub total_bytes: u64,
    pub detail_budget_bytes: Option<u64>,
    pub detail_blocked: bool,
}

/// Derive the default observatory detail storage budget in bytes from
/// `StorageConfig::max_db_size_mb` (25% of the logical DB cap when enabled).
pub fn observatory_detail_budget_bytes(config: &StorageConfig) -> Option<u64> {
    (config.max_db_size_mb > 0).then(|| {
        config
            .max_db_size_mb
            .saturating_mul(1_048_576)
            .saturating_div(OBSERVATORY_DETAIL_BUDGET_DIVISOR)
            .max(1)
    })
}

fn query_table_estimate(tx: &rusqlite::Transaction<'_>, sql: &str) -> Result<(u64, u64)> {
    let (rows, payload_bytes): (i64, i64) =
        tx.query_row(sql, [], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let rows = u64::try_from(rows.max(0)).unwrap_or(0);
    let payload_bytes = u64::try_from(payload_bytes.max(0)).unwrap_or(0);
    let estimated = payload_bytes.saturating_add(rows.saturating_mul(ROW_OVERHEAD_BYTES));
    Ok((rows, estimated))
}

fn sum_table_estimates(tx: &rusqlite::Transaction<'_>, queries: &[&str]) -> Result<(u64, u64)> {
    let mut total_rows = 0u64;
    let mut total_bytes = 0u64;
    for sql in queries {
        let (rows, bytes) = query_table_estimate(tx, sql)?;
        total_rows = total_rows.saturating_add(rows);
        total_bytes = total_bytes.saturating_add(bytes);
    }
    Ok((total_rows, total_bytes))
}

/// Compute row and byte estimates across all Agent Observatory table groups in
/// a single read snapshot and classify whether detail storage has reached its
/// configured budget.
pub fn estimate_observatory_storage(
    pool: &DbPool,
    detail_budget_bytes: Option<u64>,
) -> Result<ObservatoryStorageEstimate> {
    let mut conn = pool.get().context("acquire database connection")?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Deferred)?;

    let specs: &[(&str, &str, &[&str])] = &[
        (
            "stream_outbox",
            "detail",
            &["SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(outbox_key AS BLOB))
                  + LENGTH(CAST(stream_event_type AS BLOB))
                  + LENGTH(CAST(payload_json AS BLOB))
                  + LENGTH(CAST(expires_at AS BLOB))
                  + LENGTH(CAST(created_at AS BLOB))
               ), 0) FROM agent_stream_outbox"],
        ),
        (
            "otel_metrics",
            "detail",
            &["SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(point_key AS BLOB))
                  + LENGTH(CAST(metric_name AS BLOB))
                  + LENGTH(CAST(instrument_kind AS BLOB))
                  + LENGTH(CAST(unit AS BLOB))
                  + LENGTH(CAST(attributes_json AS BLOB))
                  + LENGTH(CAST(resource_json AS BLOB))
                  + LENGTH(CAST(value_json AS BLOB))
                  + LENGTH(CAST(exemplars_json AS BLOB))
                  + LENGTH(CAST(received_at AS BLOB))
               ), 0) FROM otel_metric_points"],
        ),
        (
            "otel_spans",
            "detail",
            &[
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(trace_id AS BLOB))
                  + LENGTH(CAST(span_id AS BLOB))
                  + LENGTH(CAST(span_name AS BLOB))
                  + LENGTH(CAST(attributes_json AS BLOB))
                  + LENGTH(CAST(resource_json AS BLOB))
                  + LENGTH(CAST(events_json AS BLOB))
                  + LENGTH(CAST(links_json AS BLOB))
                  + LENGTH(CAST(received_at AS BLOB))
               ), 0) FROM otel_spans",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(relation_key AS BLOB))
                  + LENGTH(CAST(trace_id AS BLOB))
                  + LENGTH(CAST(span_id AS BLOB))
                  + LENGTH(CAST(reason AS BLOB))
                  + LENGTH(CAST(observed_at AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM agent_run_trace_relations",
            ],
        ),
        (
            "run_events",
            "detail",
            &["SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(event_key AS BLOB))
                  + LENGTH(CAST(event_kind AS BLOB))
                  + LENGTH(CAST(source_kind AS BLOB))
                  + LENGTH(CAST(source_id AS BLOB))
                  + LENGTH(CAST(title AS BLOB))
                  + LENGTH(CAST(summary AS BLOB))
                  + LENGTH(CAST(payload_json AS BLOB))
                  + LENGTH(CAST(observed_at AS BLOB))
               ), 0) FROM agent_run_events"],
        ),
        (
            "repository_observations",
            "detail",
            &["SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(observation_key AS BLOB))
                  + LENGTH(CAST(observation_kind AS BLOB))
                  + LENGTH(CAST(COALESCE(new_head_sha, '') AS BLOB))
                  + LENGTH(CAST(summary AS BLOB))
                  + LENGTH(CAST(payload_json AS BLOB))
                  + LENGTH(CAST(observed_at AS BLOB))
               ), 0) FROM repository_observations"],
        ),
        (
            "runs_and_topology",
            "summary",
            &[
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(run_key AS BLOB))
                  + LENGTH(CAST(native_session_id AS BLOB))
                  + LENGTH(CAST(tool AS BLOB))
                  + LENGTH(CAST(status AS BLOB))
                  + LENGTH(CAST(status_reason AS BLOB))
                  + LENGTH(CAST(freshness_json AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM agent_runs",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(actor_key AS BLOB))
                  + LENGTH(CAST(native_actor_id AS BLOB))
                  + LENGTH(CAST(COALESCE(display_name, '') AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM agent_run_actors",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(relation_key AS BLOB))
                  + LENGTH(CAST(evidence_kind AS BLOB))
                  + LENGTH(CAST(evidence_source AS BLOB))
                  + LENGTH(CAST(trust_level AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM agent_run_worktrees",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(relation_key AS BLOB))
                  + LENGTH(CAST(evidence_kind AS BLOB))
                  + LENGTH(CAST(evidence_source AS BLOB))
                  + LENGTH(CAST(trust_level AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM agent_run_commits",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(repository_key AS BLOB))
                  + LENGTH(CAST(hostname AS BLOB))
                  + LENGTH(CAST(common_git_dir AS BLOB))
                  + LENGTH(CAST(primary_path AS BLOB))
                  + LENGTH(CAST(display_name AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM repositories",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(worktree_key AS BLOB))
                  + LENGTH(CAST(path AS BLOB))
                  + LENGTH(CAST(git_dir AS BLOB))
                  + LENGTH(CAST(COALESCE(branch_name, '') AS BLOB))
               ), 0) FROM repository_worktrees",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(sha AS BLOB))
                  + LENGTH(CAST(subject AS BLOB))
                  + LENGTH(CAST(changed_paths_json AS BLOB))
                  + LENGTH(CAST(metadata_json AS BLOB))
               ), 0) FROM git_commits",
                "SELECT COUNT(*), COALESCE(SUM(
                    LENGTH(CAST(cursor_type AS BLOB))
                  + LENGTH(CAST(source_name AS BLOB))
                  + LENGTH(CAST(cursor_value AS BLOB))
               ), 0) FROM agent_projection_cursors",
            ],
        ),
    ];

    let mut groups = Vec::with_capacity(specs.len());
    let mut detail_rows = 0u64;
    let mut detail_bytes = 0u64;
    let mut summary_rows = 0u64;
    let mut summary_bytes = 0u64;

    for (group, classification, queries) in specs {
        let (row_count, estimated_bytes) = sum_table_estimates(&tx, queries)?;
        if *classification == "detail" {
            detail_rows = detail_rows.saturating_add(row_count);
            detail_bytes = detail_bytes.saturating_add(estimated_bytes);
        } else {
            summary_rows = summary_rows.saturating_add(row_count);
            summary_bytes = summary_bytes.saturating_add(estimated_bytes);
        }
        groups.push(ObservatoryTableGroupEstimate {
            group: (*group).to_string(),
            classification: (*classification).to_string(),
            row_count,
            estimated_bytes,
        });
    }
    tx.commit()?;

    let total_bytes = detail_bytes.saturating_add(summary_bytes);
    let detail_blocked = detail_budget_bytes.is_some_and(|cap| detail_bytes >= cap);

    Ok(ObservatoryStorageEstimate {
        groups,
        detail_rows,
        detail_bytes,
        summary_rows,
        summary_bytes,
        total_bytes,
        detail_budget_bytes,
        detail_blocked,
    })
}

/// Evaluate the shared [`StorageBudgetState`] after a storage-budget check.
///
/// Canonical log ingest only consults `write_blocked`; observatory detail
/// writers (OTLP spans/metrics and projector detail writes) consult
/// `detail_writes_blocked()`, which engages when either the global DB/disk
/// guardrail blocks writes OR observatory detail storage exceeds its detail
/// budget.
pub fn evaluate_storage_budget_state(
    pool: &DbPool,
    config: &StorageConfig,
    outcome: &StorageEnforcementOutcome,
    detail_budget_override: Option<u64>,
) -> Result<StorageBudgetState> {
    let budget = detail_budget_override.or_else(|| observatory_detail_budget_bytes(config));
    let estimate = estimate_observatory_storage(pool, budget)?;
    Ok(StorageBudgetState {
        metrics: outcome.metrics.clone(),
        write_blocked: outcome.write_blocked,
        observatory_detail_blocked: outcome.write_blocked || estimate.detail_blocked,
    })
}

#[cfg(test)]
#[path = "agent_observatory_budget_tests.rs"]
mod tests;
