//! Bounded retention purge for Agent Observatory tables (AO-097, Contract §14).
//!
//! Purge order is strictly fixed by Contract §14:
//! 1. expired stream outbox (`agent_stream_outbox`)
//! 2. expired metric points (`otel_metric_points`)
//! 3. expired spans (`otel_spans`)
//! 4. expired run events whose source detail has expired (`agent_run_events`)
//! 5. expired repository observations (`repository_observations`)
//! 6. expired removed-worktree relations and rows when unreferenced
//!    (`agent_run_worktrees`, `repository_worktrees`)
//! 7. orphan cleanup after parent retention (`agent_run_trace_relations`,
//!    `agent_run_actors`)
//!
//! Invariants:
//! - Canonical `logs` are never touched; they retain independent retention.
//! - Terminal `agent_runs` summaries and exact `git_commits` / `agent_run_commits`
//!   metadata outlive event detail; affected runs record explicit freshness
//!   metadata (`detail_retention.pruned = true`).
//! - Dry-run and apply evaluate identical predicates so counts match exactly,
//!   and a repeated apply immediately after deletes zero rows.

use std::collections::BTreeSet;

use anyhow::{Context, Result};
use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
#[cfg(test)]
use rusqlite::Connection;
use rusqlite::{TransactionBehavior, params, params_from_iter, types::Value};
use serde::{Deserialize, Serialize};

use crate::config::AgentObservatoryRetentionConfig;

use super::DbPool;

/// Maximum rowids bound per chunked `DELETE` statement so SQLite's parameter
/// limit is never approached regardless of `cleanup_chunk_size`.
const MAX_DELETE_CHUNK: usize = 500;

#[derive(Debug, Clone)]
pub struct ObservatoryRetentionOptions {
    pub retention: AgentObservatoryRetentionConfig,
    pub outbox_retention_secs: u64,
    pub chunk_size: usize,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservatoryRetentionReport {
    pub dry_run: bool,
    pub outbox_deleted: usize,
    pub metric_points_deleted: usize,
    pub spans_deleted: usize,
    pub run_events_deleted: usize,
    pub runs_marked_detail_pruned: usize,
    pub repository_observations_deleted: usize,
    pub removed_worktree_relations_deleted: usize,
    pub removed_worktrees_deleted: usize,
    pub orphan_trace_relations_deleted: usize,
    pub orphan_actors_deleted: usize,
}

impl ObservatoryRetentionReport {
    pub fn total_deleted(&self) -> usize {
        self.outbox_deleted
            + self.metric_points_deleted
            + self.spans_deleted
            + self.run_events_deleted
            + self.repository_observations_deleted
            + self.removed_worktree_relations_deleted
            + self.removed_worktrees_deleted
            + self.orphan_trace_relations_deleted
            + self.orphan_actors_deleted
    }
}

struct RetentionCutoffs {
    now: String,
    outbox: String,
    metrics: String,
    spans: String,
    events: String,
    observations: String,
    removed_worktrees: String,
}

impl RetentionCutoffs {
    fn compute(now: DateTime<Utc>, options: &ObservatoryRetentionOptions) -> Result<Self> {
        let fmt = |dt: DateTime<Utc>| dt.to_rfc3339_opts(SecondsFormat::Millis, true);
        let sub_days = |days: u64, name: &str| -> Result<String> {
            let days_i64 =
                i64::try_from(days).with_context(|| format!("retention {name} days overflow"))?;
            let dt = now
                .checked_sub_signed(TimeDelta::days(days_i64))
                .ok_or_else(|| anyhow::anyhow!("retention {name} cutoff underflow"))?;
            Ok(fmt(dt))
        };
        let outbox_secs = i64::try_from(options.outbox_retention_secs)
            .context("outbox_retention_secs overflow")?;
        let outbox_dt = now
            .checked_sub_signed(TimeDelta::seconds(outbox_secs))
            .ok_or_else(|| anyhow::anyhow!("outbox retention cutoff underflow"))?;
        Ok(Self {
            now: fmt(now),
            outbox: fmt(outbox_dt),
            metrics: sub_days(options.retention.metrics_days, "metrics")?,
            spans: sub_days(options.retention.spans_days, "spans")?,
            events: sub_days(options.retention.events_days, "events")?,
            observations: sub_days(
                options.retention.repository_observations_days,
                "repository_observations",
            )?,
            removed_worktrees: sub_days(
                options.retention.removed_worktrees_days,
                "removed_worktrees",
            )?,
        })
    }
}

pub fn purge_agent_observatory(
    pool: &DbPool,
    options: &ObservatoryRetentionOptions,
) -> Result<ObservatoryRetentionReport> {
    purge_agent_observatory_at(pool, Utc::now(), options)
}

pub fn purge_agent_observatory_at(
    pool: &DbPool,
    now: DateTime<Utc>,
    options: &ObservatoryRetentionOptions,
) -> Result<ObservatoryRetentionReport> {
    let cutoffs = RetentionCutoffs::compute(now, options)?;
    let chunk = options.chunk_size.clamp(1, MAX_DELETE_CHUNK);
    let mut report = ObservatoryRetentionReport {
        dry_run: options.dry_run,
        ..Default::default()
    };

    // 1. Expired stream outbox (sqlite_sequence is preserved so cursor expiry remains exact).
    report.outbox_deleted = purge_by_ids(
        pool,
        "agent_stream_outbox",
        "SELECT id FROM agent_stream_outbox
          WHERE expires_at <= ?1 OR created_at < ?2
          ORDER BY id ASC LIMIT ?3",
        &[
            Value::from(cutoffs.now.clone()),
            Value::from(cutoffs.outbox.clone()),
        ],
        chunk,
        options.dry_run,
    )?;

    // 2. Expired OTLP metric points.
    report.metric_points_deleted = purge_by_ids(
        pool,
        "otel_metric_points",
        "SELECT id FROM otel_metric_points
          WHERE received_at < ?1
          ORDER BY id ASC LIMIT ?2",
        &[Value::from(cutoffs.metrics.clone())],
        chunk,
        options.dry_run,
    )?;

    // 3. Expired OTLP trace spans.
    report.spans_deleted = purge_by_ids(
        pool,
        "otel_spans",
        "SELECT id FROM otel_spans
          WHERE received_at < ?1
          ORDER BY id ASC LIMIT ?2",
        &[Value::from(cutoffs.spans.clone())],
        chunk,
        options.dry_run,
    )?;

    // 4. Expired run events whose underlying source detail has expired.
    let (events_deleted, affected_runs) =
        purge_expired_run_events(pool, &cutoffs, chunk, options.dry_run)?;
    report.run_events_deleted = events_deleted;
    report.runs_marked_detail_pruned = affected_runs;

    // 5. Expired repository observations.
    report.repository_observations_deleted = purge_by_ids(
        pool,
        "repository_observations",
        "SELECT id FROM repository_observations
          WHERE observed_at < ?1
          ORDER BY id ASC LIMIT ?2",
        &[Value::from(cutoffs.observations.clone())],
        chunk,
        options.dry_run,
    )?;

    // 6. Expired removed-worktree relations and rows when unreferenced.
    let (relations_deleted, worktrees_deleted) =
        purge_removed_worktrees(pool, &cutoffs, chunk, options.dry_run)?;
    report.removed_worktree_relations_deleted = relations_deleted;
    report.removed_worktrees_deleted = worktrees_deleted;

    // 7. Orphan cleanup after parent retention.
    report.orphan_trace_relations_deleted = purge_by_ids(
        pool,
        "agent_run_trace_relations",
        "SELECT r.id FROM agent_run_trace_relations r
          WHERE r.observed_at < ?1
            AND NOT EXISTS (
                SELECT 1 FROM otel_spans s
                 WHERE s.trace_id = r.trace_id
                   AND s.span_id = r.span_id
                   AND s.received_at >= ?1
            )
          ORDER BY r.id ASC LIMIT ?2",
        &[Value::from(cutoffs.spans.clone())],
        chunk,
        options.dry_run,
    )?;

    report.orphan_actors_deleted = purge_by_ids(
        pool,
        "agent_run_actors",
        "SELECT a.id FROM agent_run_actors a
          WHERE NOT EXISTS (SELECT 1 FROM agent_runs r WHERE r.id = a.run_id)
          ORDER BY a.id ASC LIMIT ?1",
        &[],
        chunk,
        options.dry_run,
    )?;

    Ok(report)
}

/// Shared predicate identifying `agent_run_events` rows eligible for step 4.
/// Parameters: `?1 = events_cutoff`, `?2 = spans_cutoff`, `?3 = metrics_cutoff`,
/// `?4 = observations_cutoff`.
const EXPIRED_RUN_EVENT_PREDICATE: &str = "
    e.observed_at < ?1
    AND (e.source_log_id IS NULL OR NOT EXISTS (SELECT 1 FROM logs l WHERE l.id = e.source_log_id))
    AND (
        e.source_kind != 'otel_spans'
        OR e.trace_id IS NULL
        OR e.span_id IS NULL
        OR NOT EXISTS (
            SELECT 1 FROM otel_spans s
             WHERE s.trace_id = e.trace_id
               AND s.span_id = e.span_id
               AND s.received_at >= ?2
        )
    )
    AND (
        e.source_kind != 'otel_metric_points'
        OR NOT EXISTS (
            SELECT 1 FROM otel_metric_points m
             WHERE (CAST(m.id AS TEXT) = e.source_id OR m.point_key = e.source_id)
               AND m.received_at >= ?3
        )
    )
    AND (
        e.source_kind != 'repository_observations'
        OR NOT EXISTS (
            SELECT 1 FROM repository_observations o
             WHERE (CAST(o.id AS TEXT) = e.source_id OR o.observation_key = e.source_id)
               AND o.observed_at >= ?4
        )
    )
    AND (
        e.source_kind != 'llm_invocations'
        OR NOT EXISTS (
            SELECT 1 FROM llm_invocations li
             WHERE CAST(li.id AS TEXT) = e.source_id
        )
    )
";

fn purge_expired_run_events(
    pool: &DbPool,
    cutoffs: &RetentionCutoffs,
    chunk: usize,
    dry_run: bool,
) -> Result<(usize, usize)> {
    let params_base = [
        Value::from(cutoffs.events.clone()),
        Value::from(cutoffs.spans.clone()),
        Value::from(cutoffs.metrics.clone()),
        Value::from(cutoffs.observations.clone()),
    ];

    if dry_run {
        let conn = pool.get()?;
        let count_sql = format!(
            "SELECT COUNT(*), COUNT(DISTINCT e.run_id)
               FROM agent_run_events e
              WHERE {EXPIRED_RUN_EVENT_PREDICATE}"
        );
        let (events, runs): (i64, i64) =
            conn.query_row(&count_sql, params_from_iter(params_base), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        return Ok((events.max(0) as usize, runs.max(0) as usize));
    }

    let select_sql = format!(
        "SELECT e.id, e.run_id
           FROM agent_run_events e
          WHERE {EXPIRED_RUN_EVENT_PREDICATE}
          ORDER BY e.id ASC LIMIT ?5"
    );

    let mut total_deleted = 0usize;
    let mut affected_runs = BTreeSet::<i64>::new();
    loop {
        let batch: Vec<(i64, i64)> = {
            let conn = pool.get()?;
            let mut stmt = conn.prepare(&select_sql)?;
            let mut bound = params_base.to_vec();
            bound.push(Value::from(chunk as i64));
            stmt.query_map(params_from_iter(bound), |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if batch.is_empty() {
            break;
        }
        let ids: Vec<i64> = batch.iter().map(|(id, _)| *id).collect();
        for &(_, run_id) in &batch {
            affected_runs.insert(run_id);
        }
        let deleted = delete_id_chunk(pool, "agent_run_events", &ids)?;
        total_deleted += deleted;
        if batch.len() < chunk {
            break;
        }
    }

    if !affected_runs.is_empty() {
        mark_runs_detail_pruned(pool, &affected_runs, &cutoffs.events)?;
    }

    Ok((total_deleted, affected_runs.len()))
}

fn mark_runs_detail_pruned(
    pool: &DbPool,
    run_ids: &BTreeSet<i64>,
    events_cutoff: &str,
) -> Result<()> {
    let ids: Vec<i64> = run_ids.iter().copied().collect();
    for chunk in ids.chunks(MAX_DELETE_CHUNK) {
        let mut conn = crate::db::write_conn(pool)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for &run_id in chunk {
            let existing: Option<String> = tx
                .query_row(
                    "SELECT freshness_json FROM agent_runs WHERE id = ?1",
                    [run_id],
                    |row| row.get(0),
                )
                .ok();
            let Some(raw) = existing else {
                continue;
            };
            let mut obj = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            obj.insert(
                "detail_retention".to_string(),
                serde_json::json!({
                    "pruned": true,
                    "events_cutoff": events_cutoff,
                }),
            );
            let updated = serde_json::Value::Object(obj).to_string();
            tx.execute(
                "UPDATE agent_runs SET freshness_json = ?2 WHERE id = ?1",
                params![run_id, updated],
            )?;
        }
        tx.commit()?;
    }
    Ok(())
}

fn purge_removed_worktrees(
    pool: &DbPool,
    cutoffs: &RetentionCutoffs,
    chunk: usize,
    dry_run: bool,
) -> Result<(usize, usize)> {
    // A removed worktree is eligible only when older than `removed_worktrees_days`
    // and unreferenced by any non-terminal run, any retained run event, any commit
    // attribution, or any retained repository observation.
    let select_worktrees_sql = format!(
        "SELECT w.id
           FROM repository_worktrees w
          WHERE w.removed_at IS NOT NULL
            AND w.removed_at < ?1
            AND NOT EXISTS (
                SELECT 1 FROM agent_runs r
                 WHERE r.primary_worktree_id = w.id
                   AND r.status NOT IN ('completed', 'failed', 'abandoned')
            )
            AND NOT EXISTS (
                SELECT 1 FROM agent_run_worktrees rw
                JOIN agent_runs r ON r.id = rw.run_id
                 WHERE rw.worktree_id = w.id
                   AND r.status NOT IN ('completed', 'failed', 'abandoned')
            )
            AND NOT EXISTS (
                SELECT 1 FROM agent_run_events e
                 WHERE e.worktree_id = w.id
                   AND NOT ({EXPIRED_RUN_EVENT_PREDICATE_SHIFTED})
            )
            AND NOT EXISTS (
                SELECT 1 FROM agent_run_commits rc
                 WHERE rc.worktree_id = w.id
            )
            AND NOT EXISTS (
                SELECT 1 FROM repository_observations o
                 WHERE o.worktree_id = w.id
                   AND o.observed_at >= ?5
            )
          ORDER BY w.id ASC",
        EXPIRED_RUN_EVENT_PREDICATE_SHIFTED = EXPIRED_RUN_EVENT_PREDICATE
            .replace("?4", "?5")
            .replace("?3", "?4")
            .replace("?2", "?3")
            .replace("?1", "?2"),
    );

    let bound = [
        Value::from(cutoffs.removed_worktrees.clone()),
        Value::from(cutoffs.events.clone()),
        Value::from(cutoffs.spans.clone()),
        Value::from(cutoffs.metrics.clone()),
        Value::from(cutoffs.observations.clone()),
    ];

    let eligible_ids: Vec<i64> = {
        let conn = pool.get()?;
        let mut stmt = conn.prepare(&select_worktrees_sql)?;
        stmt.query_map(params_from_iter(bound), |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    if eligible_ids.is_empty() {
        return Ok((0, 0));
    }

    if dry_run {
        let conn = pool.get()?;
        let mut rel_count = 0usize;
        for id_chunk in eligible_ids.chunks(chunk) {
            let placeholders = placeholders(id_chunk.len());
            let sql = format!(
                "SELECT COUNT(*) FROM agent_run_worktrees WHERE worktree_id IN ({placeholders})"
            );
            let n: i64 =
                conn.query_row(&sql, params_from_iter(id_chunk.iter().copied()), |row| {
                    row.get(0)
                })?;
            rel_count += n.max(0) as usize;
        }
        return Ok((rel_count, eligible_ids.len()));
    }

    let mut total_relations = 0usize;
    let mut total_worktrees = 0usize;
    for id_chunk in eligible_ids.chunks(chunk) {
        let mut conn = crate::db::write_conn(pool)?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let placeholders = placeholders(id_chunk.len());
        let del_rel_sql =
            format!("DELETE FROM agent_run_worktrees WHERE worktree_id IN ({placeholders})");
        total_relations += tx.execute(&del_rel_sql, params_from_iter(id_chunk.iter().copied()))?;
        let del_wt_sql = format!("DELETE FROM repository_worktrees WHERE id IN ({placeholders})");
        total_worktrees += tx.execute(&del_wt_sql, params_from_iter(id_chunk.iter().copied()))?;
        tx.commit()?;
    }

    Ok((total_relations, total_worktrees))
}

fn purge_by_ids(
    pool: &DbPool,
    table: &str,
    select_limit_sql: &str,
    fixed_params: &[Value],
    chunk: usize,
    dry_run: bool,
) -> Result<usize> {
    if dry_run {
        let conn = pool.get()?;
        // Count directly with an outer wrapper over the caller's exact predicate
        // (stripping the trailing `ORDER BY ... LIMIT ?N`).
        let base_select = select_limit_sql
            .rsplit_once("ORDER BY")
            .map(|(head, _)| head)
            .unwrap_or(select_limit_sql);
        let count_sql = format!("SELECT COUNT(*) FROM ({base_select})");
        let count: i64 = conn.query_row(
            &count_sql,
            params_from_iter(fixed_params.iter().cloned()),
            |row| row.get(0),
        )?;
        return Ok(count.max(0) as usize);
    }

    let mut total = 0usize;
    loop {
        let ids: Vec<i64> = {
            let conn = pool.get()?;
            let mut stmt = conn.prepare(select_limit_sql)?;
            let mut bound = fixed_params.to_vec();
            bound.push(Value::from(chunk as i64));
            stmt.query_map(params_from_iter(bound), |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        if ids.is_empty() {
            break;
        }
        let deleted = delete_id_chunk(pool, table, &ids)?;
        total += deleted;
        if ids.len() < chunk {
            break;
        }
    }
    Ok(total)
}

fn delete_id_chunk(pool: &DbPool, table: &str, ids: &[i64]) -> Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let mut conn = crate::db::write_conn(pool)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let placeholders = placeholders(ids.len());
    let sql = format!("DELETE FROM {table} WHERE id IN ({placeholders})");
    let deleted = tx.execute(&sql, params_from_iter(ids.iter().copied()))?;
    tx.commit()?;
    Ok(deleted)
}

fn placeholders(count: usize) -> String {
    let mut out = String::with_capacity(count.saturating_mul(2));
    for idx in 0..count {
        if idx > 0 {
            out.push(',');
        }
        out.push('?');
    }
    out
}

/// Run `PRAGMA foreign_key_check` and return any violations (empty = clean).
#[cfg(test)]
fn foreign_key_violations(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let rows = stmt
        .query_map([], |row| {
            let table: String = row.get(0)?;
            let rowid: i64 = row.get(1)?;
            let parent: String = row.get(2)?;
            Ok(format!("{table}:{rowid}->{parent}"))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[cfg(test)]
#[path = "agent_observatory_retention_tests.rs"]
mod tests;
