//! Bounded, cancellable Agent Observatory projector and Git reconcile workers.

use crate::agent_observatory::projector::{project_agent_source_with_cursor, project_log_row};
use crate::config::AgentObservatoryConfig;
use crate::db::agent_observatory::{
    AgentSourceKind, advance_projection_cursor, page_agent_sources, projection_cursor,
    projection_wake_receiver, record_projection_health,
};
use crate::db::agent_observatory_status::read_observatory_db_status;
use crate::db::page_agent_projection_logs;
use crate::db::{
    DbPool, StorageBudgetState, TRANSIENT_SQLITE_RETRY_DELAYS_MS, is_pool_acquire_failure,
    is_transient_sqlite_lock,
};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[path = "agent_observatory_git.rs"]
mod git;

pub(super) use git::spawn_git_reconcile;
#[cfg(test)]
use git::{
    GitReconcileCursor, decode_git_reconcile_cursor, encode_git_reconcile_cursor,
    load_git_reconcile_cursor, next_repository_index,
};

const SOURCE_KINDS: [AgentSourceKind; 7] = [
    AgentSourceKind::Mcp,
    AgentSourceKind::Hook,
    AgentSourceKind::Skill,
    AgentSourceKind::Llm,
    AgentSourceKind::OtelSpan,
    AgentSourceKind::OtelMetric,
    AgentSourceKind::RepositoryObservation,
];
const AGENT_SOURCE_PAGE_MAX: usize = 500;

fn source_name(kind: AgentSourceKind) -> &'static str {
    kind.as_str()
}

fn projector_retry_delay_ms(attempt: usize) -> u64 {
    let index = attempt
        .saturating_sub(1)
        .min(TRANSIENT_SQLITE_RETRY_DELAYS_MS.len() - 1);
    TRANSIENT_SQLITE_RETRY_DELAYS_MS[index]
}

/// Page limits for one projection cycle. Copied out of
/// `AgentObservatoryConfig` so the cycle body can move into `spawn_blocking`
/// without cloning the whole config every tick.
#[derive(Debug, Clone, Copy)]
struct ProjectionLimits {
    page_rows: usize,
    page_bytes: usize,
}

/// What one projection cycle did, returned from the blocking thread to the
/// async loop that owns the retry ladder and the health write.
///
/// The cycle used to accumulate these five values inline across a dozen
/// interleaved DB calls in the async task; they are a struct so the whole body
/// can move onto a blocking thread as a unit.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProjectionCycle {
    pub(crate) projected: usize,
    pub(crate) healthy: bool,
    pub(crate) had_error: bool,
    pub(crate) retry_safe_errors_only: bool,
    pub(crate) oversized_first_rows: usize,
    pub(crate) storage_blocked: bool,
    pub(crate) blocked_pending_rows: u64,
}

impl ProjectionCycle {
    const fn new() -> Self {
        Self {
            projected: 0,
            healthy: true,
            had_error: false,
            retry_safe_errors_only: true,
            oversized_first_rows: 0,
            storage_blocked: false,
            blocked_pending_rows: 0,
        }
    }

    const fn storage_blocked(pending_rows: u64) -> Self {
        Self {
            projected: 0,
            healthy: false,
            had_error: true,
            retry_safe_errors_only: true,
            oversized_first_rows: 0,
            storage_blocked: true,
            blocked_pending_rows: pending_rows,
        }
    }

    /// A cycle that never ran (blocking task panicked or was cancelled). Not
    /// retry-safe: a panic is not backpressure, so it must not feed the
    /// transient-retry ladder.
    const fn aborted() -> Self {
        Self {
            projected: 0,
            healthy: false,
            had_error: true,
            retry_safe_errors_only: false,
            oversized_first_rows: 0,
            storage_blocked: false,
            blocked_pending_rows: 0,
        }
    }

    fn record_error(&mut self, error: &anyhow::Error) {
        self.healthy = false;
        self.had_error = true;
        self.retry_safe_errors_only &= projection_error_is_retry_safe(error);
    }
}

/// True when a projection failure is worth backing off and retrying rather
/// than treated as a persistent fault.
///
/// Covers pool-acquisition failures as well as SQLite BUSY/LOCKED. Under
/// contention the projector's own `pool.get()` is what times out, and
/// classifying that as a hard error dropped it onto the plain poll interval
/// instead of the backoff ladder — adding pressure to the exact condition that
/// caused it.
fn projection_error_is_retry_safe(error: &anyhow::Error) -> bool {
    is_transient_sqlite_lock(error) || is_pool_acquire_failure(error)
}

/// One full projection pass: logs, then each agent source kind.
///
/// Every call in here is a blocking pool call, so this runs on a blocking
/// thread — see the `spawn_blocking` in [`spawn_projector`].
fn run_projection_cycle(pool: &DbPool, limits: ProjectionLimits) -> ProjectionCycle {
    let mut cycle = ProjectionCycle::new();
    let log_page = projection_cursor(pool, "logs")
        .and_then(|value| {
            if value.is_empty() {
                Ok(0)
            } else {
                value.parse::<i64>().map_err(anyhow::Error::from)
            }
        })
        .and_then(|cursor| page_agent_projection_logs(pool, cursor, limits.page_rows));
    match log_page {
        Ok(rows) => {
            let mut page_bytes = 0usize;
            let mut last_processed_log_id = None;
            for (processed, row) in rows.into_iter().enumerate() {
                page_bytes = page_bytes.saturating_add(row.message.len());
                if page_bytes > limits.page_bytes && processed > 0 {
                    break;
                }
                cycle.oversized_first_rows +=
                    usize::from(page_bytes > limits.page_bytes && processed == 0);
                match project_log_row(pool, &row) {
                    Ok(_) => {
                        cycle.projected += 1;
                        last_processed_log_id = Some(row.id);
                    }
                    Err(error) => {
                        cycle.record_error(&error);
                        tracing::error!(error = %error, "Agent Observatory log projection failed");
                        break;
                    }
                }
            }
            // Projection writes are idempotent. Advancing once per successful
            // page avoids one cursor transaction for every irrelevant log row;
            // if this commit fails, replaying the page is safe.
            if let Some(last_processed_log_id) = last_processed_log_id
                && let Err(error) =
                    advance_projection_cursor(pool, "logs", &last_processed_log_id.to_string())
            {
                cycle.record_error(&error);
                tracing::error!(error = %error, "Agent Observatory log cursor advance failed");
            }
        }
        Err(error) => {
            cycle.record_error(&error);
            tracing::error!(error = %error, "Agent Observatory log page failed");
        }
    }
    for kind in SOURCE_KINDS {
        let name = source_name(kind);
        let cursor = match projection_cursor(pool, name) {
            Ok(cursor) => cursor,
            Err(error) => {
                cycle.record_error(&error);
                tracing::error!(source_kind = ?kind, error = %error,
                    "Agent Observatory source cursor load failed");
                continue;
            }
        };
        match page_agent_sources(
            pool,
            kind,
            &cursor,
            limits.page_rows.min(AGENT_SOURCE_PAGE_MAX),
        ) {
            Ok(page) => {
                let mut page_bytes = 0usize;
                for (processed, record) in page.records.iter().enumerate() {
                    page_bytes = page_bytes.saturating_add(format!("{record:?}").len());
                    if page_bytes > limits.page_bytes && processed > 0 {
                        break;
                    }
                    cycle.oversized_first_rows +=
                        usize::from(page_bytes > limits.page_bytes && processed == 0);
                    let next_cursor = record.next_cursor();
                    match project_agent_source_with_cursor(pool, record, name, &next_cursor) {
                        Ok(_) => cycle.projected += 1,
                        Err(error) => {
                            cycle.record_error(&error);
                            tracing::error!(
                                source_kind = ?kind,
                                error = %error,
                                "Agent Observatory source projection failed"
                            );
                            break;
                        }
                    }
                }
            }
            Err(error) => {
                cycle.record_error(&error);
                tracing::error!(source_kind = ?kind, error = %error,
                    "Agent Observatory source page failed");
            }
        }
    }
    cycle
}

/// One projection pass with storage-budget enforcement (AO-098).
///
/// When observatory detail writes are blocked by the storage budget, this holds
/// every source cursor unchanged (zero silent skips/loss) and reports pending
/// backlog so the worker records `degraded` health and retries once space
/// recovers.
pub(crate) fn run_projection_cycle_with_budget(
    pool: &DbPool,
    page_rows: usize,
    page_bytes: usize,
    storage_state: &Mutex<Option<StorageBudgetState>>,
) -> ProjectionCycle {
    let blocked = storage_state
        .lock()
        .as_ref()
        .is_some_and(StorageBudgetState::detail_writes_blocked);
    if blocked {
        let pending_rows = read_observatory_db_status(pool)
            .map(|status| status.cursors.iter().map(|c| c.lag_rows).sum())
            .unwrap_or(0);
        tracing::warn!(
            pending_rows,
            "Agent Observatory projection blocked by storage budget; holding source cursors"
        );
        return ProjectionCycle::storage_blocked(pending_rows);
    }
    run_projection_cycle(
        pool,
        ProjectionLimits {
            page_rows,
            page_bytes,
        },
    )
}

pub(super) fn spawn_projector(
    token: CancellationToken,
    pool: Arc<DbPool>,
    config: AgentObservatoryConfig,
    storage_state: Arc<Mutex<Option<StorageBudgetState>>>,
) -> Option<JoinHandle<()>> {
    config.enabled.then(|| {
        let mut wake = projection_wake_receiver();
        let limits = ProjectionLimits {
            page_rows: config.projector_page_rows,
            page_bytes: config.projector_page_bytes,
        };
        tokio::spawn(async move {
            let mut consecutive_retry_safe_failures = 0usize;
            let mut blocked_cycles = 0u64;
            loop {
                if token.is_cancelled() {
                    break;
                }
                let cycle = {
                    let pool = Arc::clone(&pool);
                    let storage_state = Arc::clone(&storage_state);
                    match tokio::task::spawn_blocking(move || {
                        run_projection_cycle_with_budget(
                            &pool,
                            limits.page_rows,
                            limits.page_bytes,
                            &storage_state,
                        )
                    })
                    .await
                    {
                        Ok(cycle) => cycle,
                        Err(error) => {
                            tracing::error!(error = %error,
                                "Agent Observatory projection cycle task failed");
                            ProjectionCycle::aborted()
                        }
                    }
                };
                let retry_safe_failure = cycle.had_error && cycle.retry_safe_errors_only;
                let retry_delay_ms = if retry_safe_failure {
                    consecutive_retry_safe_failures =
                        consecutive_retry_safe_failures.saturating_add(1);
                    Some(projector_retry_delay_ms(consecutive_retry_safe_failures))
                } else {
                    consecutive_retry_safe_failures = 0;
                    None
                };
                if cycle.storage_blocked {
                    blocked_cycles = blocked_cycles.saturating_add(1);
                }
                let status = if cycle.healthy {
                    "ok"
                } else if cycle.storage_blocked {
                    "degraded"
                } else {
                    "error"
                };
                let detail = if cycle.storage_blocked {
                    format!(
                        "storage_budget_blocked=true,blocked_cycles={blocked_cycles},blocked_pending_rows={},retry_policy=hold_cursor_until_budget_recovers,retry_delay_ms={}",
                        cycle.blocked_pending_rows,
                        retry_delay_ms.unwrap_or(0)
                    )
                } else {
                    format!(
                        "projected={},oversized_first_rows={},blocked_cycles={blocked_cycles},retry_safe={retry_safe_failure},retry_delay_ms={}",
                        cycle.projected,
                        cycle.oversized_first_rows,
                        retry_delay_ms.unwrap_or(0)
                    )
                };
                record_health_blocking(&pool, "projector", status, detail).await;
                tracing::debug!(
                    projected = cycle.projected,
                    "Agent Observatory projector cycle completed"
                );
                if cycle.healthy {
                    tokio::select! {
                        biased;
                        () = token.cancelled() => break,
                        _ = wake.recv() => {},
                        () = tokio::time::sleep(Duration::from_millis(config.projector_poll_ms)) => {}
                    }
                } else {
                    let delay_ms = retry_delay_ms.unwrap_or(config.projector_poll_ms);
                    tokio::select! {
                        biased;
                        () = token.cancelled() => break,
                        () = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                    }
                }
            }
        })
    })
}

/// `record_projection_health` off the async task — it is another blocking pool
/// call, and it runs on the error path, which is exactly when the pool is
/// contended.
async fn record_health_blocking(
    pool: &Arc<DbPool>,
    lane: &'static str,
    status: &str,
    detail: String,
) {
    let pool = Arc::clone(pool);
    let status = status.to_string();
    let result = tokio::task::spawn_blocking(move || {
        record_projection_health(&pool, lane, &status, &detail)
    })
    .await;
    match result {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::error!(lane, error = %error,
            "Agent Observatory health write failed"),
        Err(error) => tracing::error!(lane, error = %error,
            "Agent Observatory health write task failed"),
    }
}

#[cfg(test)]
#[path = "agent_observatory_tests.rs"]
mod tests;
