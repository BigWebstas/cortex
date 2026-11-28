//! Read-only status queries for the Agent Observatory.

use anyhow::{Context, Result};
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};

use super::DbPool;

const SOURCE_ORDER: &[(&str, Option<&str>)] = &[
    ("logs", Some("logs")),
    ("mcp_events", Some("ai_mcp_events")),
    ("hook_events", Some("ai_hook_events")),
    ("skill_events", Some("ai_skill_events")),
    ("llm_invocations", None),
    ("otel_spans", Some("otel_spans")),
    ("otel_metric_points", Some("otel_metric_points")),
    ("repository_observations", Some("repository_observations")),
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectionCursorSnapshot {
    pub source_name: String,
    pub last_source_id: String,
    pub source_max_id: String,
    pub lag_rows: u64,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerHealthSnapshot {
    pub worker: String,
    pub status: String,
    pub detail: String,
    pub attempts: u64,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutboxBoundsSnapshot {
    pub oldest_id: Option<String>,
    pub latest_id: Option<String>,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OtlpSignalSnapshot {
    pub spans_count: u64,
    pub latest_span_received_at: Option<String>,
    pub metric_points_count: u64,
    pub latest_metric_received_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitTopologySnapshot {
    pub repositories: u64,
    pub active_worktrees: u64,
    pub removed_worktrees: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservatoryDbStatus {
    pub schema_version: i64,
    pub mismatched_projection_runs: u64,
    pub cursors: Vec<ProjectionCursorSnapshot>,
    pub projector_health: Option<WorkerHealthSnapshot>,
    pub git_health: Option<WorkerHealthSnapshot>,
    pub outbox: OutboxBoundsSnapshot,
    pub otlp: OtlpSignalSnapshot,
    pub git_topology: GitTopologySnapshot,
}

#[derive(Debug, serde::Deserialize)]
struct LlmCursor {
    #[serde(alias = "started_at")]
    ready_at: String,
    id: String,
}

fn read_cursor_row(
    tx: &rusqlite::Transaction<'_>,
    source_name: &str,
) -> Result<(String, Option<String>)> {
    let row = tx
        .query_row(
            "SELECT cursor_value, updated_at FROM agent_projection_cursors
              WHERE cursor_type = 'source' AND source_name = ?1",
            [source_name],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    Ok(row.unwrap_or_else(|| (String::new(), None)))
}

fn numeric_source_status(
    tx: &rusqlite::Transaction<'_>,
    source_name: &str,
    table: &str,
) -> Result<ProjectionCursorSnapshot> {
    let (raw_cursor, updated_at) = read_cursor_row(tx, source_name)?;
    let last_id = raw_cursor.trim().parse::<i64>().unwrap_or(0);
    let max_sql = format!("SELECT COALESCE(MAX(id), 0) FROM {table}");
    let max_id: i64 = tx.query_row(&max_sql, [], |row| row.get(0))?;
    let lag_sql = format!("SELECT COUNT(*) FROM {table} WHERE id > ?1");
    let lag_rows: i64 = tx.query_row(&lag_sql, [last_id], |row| row.get(0))?;
    Ok(ProjectionCursorSnapshot {
        source_name: source_name.to_string(),
        last_source_id: last_id.to_string(),
        source_max_id: max_id.to_string(),
        lag_rows: u64::try_from(lag_rows.max(0)).unwrap_or(0),
        updated_at,
    })
}

fn llm_source_status(tx: &rusqlite::Transaction<'_>) -> Result<ProjectionCursorSnapshot> {
    let (raw_cursor, updated_at) = read_cursor_row(tx, "llm_invocations")?;
    let max_row = tx
        .query_row(
            "SELECT finished_at, id FROM llm_invocations
              WHERE finished_at IS NOT NULL
              ORDER BY finished_at DESC, id DESC LIMIT 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let source_max_id = max_row.map_or_else(
        || "0".to_string(),
        |(ready_at, id)| format!("{ready_at}|{id}"),
    );
    let (last_source_id, lag_rows): (String, i64) =
        match serde_json::from_str::<LlmCursor>(raw_cursor.trim()) {
            Ok(cursor) => {
                let lag: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM llm_invocations
                      WHERE finished_at IS NOT NULL
                        AND (finished_at > ?1 OR (finished_at = ?1 AND id > ?2))",
                    rusqlite::params![cursor.ready_at, cursor.id],
                    |row| row.get(0),
                )?;
                (format!("{}|{}", cursor.ready_at, cursor.id), lag)
            }
            Err(_) => {
                let lag: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM llm_invocations WHERE finished_at IS NOT NULL",
                    [],
                    |row| row.get(0),
                )?;
                ("0".to_string(), lag)
            }
        };
    Ok(ProjectionCursorSnapshot {
        source_name: "llm_invocations".to_string(),
        last_source_id,
        source_max_id,
        lag_rows: u64::try_from(lag_rows.max(0)).unwrap_or(0),
        updated_at,
    })
}

fn read_worker_health(
    tx: &rusqlite::Transaction<'_>,
    worker: &str,
) -> Result<Option<WorkerHealthSnapshot>> {
    let row = tx
        .query_row(
            "SELECT cursor_value, updated_at FROM agent_projection_cursors
              WHERE cursor_type = 'health' AND source_name = ?1",
            [worker],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let Some((raw, updated_at)) = row else {
        return Ok(None);
    };
    let parsed: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
    Ok(Some(WorkerHealthSnapshot {
        worker: worker.to_string(),
        status: parsed
            .get("status")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        detail: parsed
            .get("detail")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string(),
        attempts: parsed
            .get("attempts")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0),
        updated_at,
    }))
}

/// Capture a consistent read-only snapshot of Observatory storage, cursor lag,
/// worker health, outbox bounds, and OTLP telemetry counters.
pub fn read_observatory_db_status(pool: &DbPool) -> Result<ObservatoryDbStatus> {
    let mut connection = pool.get().context("acquire database connection")?;
    let tx = connection.transaction_with_behavior(TransactionBehavior::Deferred)?;
    let schema_version: i64 = tx
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0);
    let mismatched_projection_runs: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM agent_runs WHERE projection_version != ?1",
            [i64::from(
                crate::agent_observatory::AGENT_OBSERVATORY_PROJECTION_VERSION,
            )],
            |row| row.get(0),
        )
        .unwrap_or(0);

    let mut cursors = Vec::with_capacity(SOURCE_ORDER.len());
    for (source_name, table) in SOURCE_ORDER {
        let snapshot = match table {
            Some(table) => numeric_source_status(&tx, source_name, table)?,
            None => llm_source_status(&tx)?,
        };
        cursors.push(snapshot);
    }

    let projector_health = read_worker_health(&tx, "projector")?;
    let git_health = read_worker_health(&tx, "git")?;

    let (oldest_id, latest_id, outbox_count): (Option<i64>, Option<i64>, i64) = tx.query_row(
        "SELECT MIN(id), MAX(id), COUNT(*) FROM agent_stream_outbox",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let (spans_count, latest_span_received_at): (i64, Option<String>) = tx.query_row(
        "SELECT COUNT(*), MAX(received_at) FROM otel_spans",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let (metric_points_count, latest_metric_received_at): (i64, Option<String>) = tx.query_row(
        "SELECT COUNT(*), MAX(received_at) FROM otel_metric_points",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let repositories: i64 = tx.query_row(
        "SELECT COUNT(*) FROM repositories WHERE removed_at IS NULL",
        [],
        |row| row.get(0),
    )?;
    let active_worktrees: i64 = tx.query_row(
        "SELECT COUNT(*) FROM repository_worktrees WHERE removed_at IS NULL",
        [],
        |row| row.get(0),
    )?;
    let removed_worktrees: i64 = tx.query_row(
        "SELECT COUNT(*) FROM repository_worktrees WHERE removed_at IS NOT NULL",
        [],
        |row| row.get(0),
    )?;
    tx.commit()?;

    Ok(ObservatoryDbStatus {
        schema_version,
        mismatched_projection_runs: u64::try_from(mismatched_projection_runs.max(0)).unwrap_or(0),
        cursors,
        projector_health,
        git_health,
        outbox: OutboxBoundsSnapshot {
            oldest_id: oldest_id.map(|id| id.to_string()),
            latest_id: latest_id.map(|id| id.to_string()),
            count: u64::try_from(outbox_count.max(0)).unwrap_or(0),
        },
        otlp: OtlpSignalSnapshot {
            spans_count: u64::try_from(spans_count.max(0)).unwrap_or(0),
            latest_span_received_at,
            metric_points_count: u64::try_from(metric_points_count.max(0)).unwrap_or(0),
            latest_metric_received_at,
        },
        git_topology: GitTopologySnapshot {
            repositories: u64::try_from(repositories.max(0)).unwrap_or(0),
            active_worktrees: u64::try_from(active_worktrees.max(0)).unwrap_or(0),
            removed_worktrees: u64::try_from(removed_worktrees.max(0)).unwrap_or(0),
        },
    })
}
