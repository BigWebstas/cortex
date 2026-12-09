//! MCP state and shared Agent Observatory stream hub accessors on [`RuntimeCore`].

use std::sync::Arc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::agent_observatory::stream::StreamHub;
use crate::config::{AgentObservatoryConfig, StorageConfig};
use crate::db::{
    self, DbPool, ObservatoryRetentionOptions, StorageBudgetState, StorageEnforcementOutcome,
};
use crate::mcp;

use super::{RuntimeCore, agent_observatory};

/// Run periodic WAL checkpoint + incremental vacuum and record checkpoint
/// telemetry so the System Health UI observes WAL state without running a
/// checkpoint on GET requests.
pub(super) fn run_periodic_sqlite_maintenance(
    pool: &DbPool,
    storage: &StorageConfig,
    observability: &crate::observability::RuntimeObservability,
) {
    let threshold = storage.wal_checkpoint_threshold_bytes();
    match db::maybe_checkpoint_wal_by_size(pool, &storage.db_path, threshold) {
        Ok(Some((busy, log_frames, checkpointed_frames))) => {
            observability.system_health.record_wal_checkpoint(
                "passive",
                busy,
                log_frames,
                checkpointed_frames,
            );
            if !db::wal_checkpoint_complete(busy, log_frames, checkpointed_frames) {
                tracing::warn!(
                    busy,
                    log_frames,
                    checkpointed_frames,
                    "WAL threshold checkpoint incomplete"
                );
                // Escalate to a bounded RESTART checkpoint when the WAL has
                // grown past 4x the threshold so long-lived readers cannot
                // silently grow the WAL into multiple gigabytes.
                let wal_size = std::fs::metadata(db::sqlite_sidecar_path(&storage.db_path, "wal"))
                    .map(|m| m.len())
                    .unwrap_or(0);
                let escalation_bytes = threshold.saturating_mul(4);
                if escalation_bytes > 0 && wal_size >= escalation_bytes {
                    match db::db_wal_checkpoint(pool, "restart") {
                        Ok((r_busy, r_log, r_ckpt)) => {
                            observability
                                .system_health
                                .record_wal_checkpoint("restart", r_busy, r_log, r_ckpt);
                            if db::wal_checkpoint_complete(r_busy, r_log, r_ckpt) {
                                let _ = db::db_wal_checkpoint(pool, "truncate");
                                tracing::info!(
                                    wal_size_mb = wal_size / (1024 * 1024),
                                    checkpointed_frames = r_ckpt,
                                    "Escalated WAL restart+truncate checkpoint completed"
                                );
                            } else {
                                tracing::warn!(
                                    busy = r_busy,
                                    log_frames = r_log,
                                    checkpointed_frames = r_ckpt,
                                    wal_size_mb = wal_size / (1024 * 1024),
                                    "Escalated WAL restart checkpoint incomplete"
                                );
                            }
                        }
                        Err(error) => {
                            observability
                                .system_health
                                .record_wal_checkpoint_error("restart", &error.to_string());
                            tracing::warn!(
                                error = %error,
                                "Escalated WAL restart checkpoint failed (non-fatal)"
                            );
                        }
                    }
                }
            }
        }
        Ok(None) => {}
        Err(error) => {
            observability
                .system_health
                .record_wal_checkpoint_error("passive", &error.to_string());
            tracing::warn!(error = %error, "WAL threshold checkpoint skipped (non-fatal)");
        }
    }
    if let Err(error) = db::db_incremental_vacuum(pool, 1000) {
        tracing::warn!(error = %error, "Periodic incremental vacuum skipped (non-fatal)");
    }
}

/// Build [`StorageBudgetState`] including Agent Observatory detail-budget
/// classification. Falls back to `outcome.write_blocked` if estimating
/// observatory tables fails so canonical storage enforcement is never aborted.
pub(super) fn build_storage_budget_state(
    pool: &DbPool,
    storage: &StorageConfig,
    outcome: &StorageEnforcementOutcome,
) -> StorageBudgetState {
    match db::evaluate_storage_budget_state(pool, storage, outcome, None) {
        Ok(state) => state,
        Err(error) => {
            tracing::warn!(
                error = %error,
                "Agent Observatory detail storage estimate failed; falling back to global write_blocked"
            );
            StorageBudgetState {
                metrics: outcome.metrics.clone(),
                write_blocked: outcome.write_blocked,
                observatory_detail_blocked: outcome.write_blocked,
            }
        }
    }
}

/// Run bounded auxiliary retention ticks (Agent Observatory + old
/// `error_signature_windows`) inside the hourly maintenance pass. Failures are
/// logged and never abort canonical log retention.
pub(super) fn run_observatory_retention_tick(
    pool: &DbPool,
    config: &AgentObservatoryConfig,
    retention_days: u32,
    chunk_size: usize,
) -> usize {
    if let Err(error) = db::purge_old_error_signature_windows(pool, retention_days, chunk_size) {
        tracing::error!(
            error = %error,
            "error_signature_windows retention purge failed; continuing"
        );
    }
    let options = ObservatoryRetentionOptions {
        retention: config.retention.clone(),
        outbox_retention_secs: config.stream.outbox_retention_secs,
        chunk_size,
        dry_run: false,
    };
    match db::purge_agent_observatory(pool, &options) {
        Ok(report) => {
            let total = report.total_deleted();
            if total > 0 {
                tracing::info!(
                    outbox = report.outbox_deleted,
                    metrics = report.metric_points_deleted,
                    spans = report.spans_deleted,
                    run_events = report.run_events_deleted,
                    runs_marked_detail_pruned = report.runs_marked_detail_pruned,
                    repository_observations = report.repository_observations_deleted,
                    removed_worktree_relations = report.removed_worktree_relations_deleted,
                    removed_worktrees = report.removed_worktrees_deleted,
                    orphan_trace_relations = report.orphan_trace_relations_deleted,
                    orphan_actors = report.orphan_actors_deleted,
                    total_deleted = total,
                    "Agent Observatory retention purge completed"
                );
            }
            total
        }
        Err(error) => {
            tracing::error!(
                error = %error,
                "Agent Observatory retention purge failed; continuing"
            );
            0
        }
    }
}

impl RuntimeCore {
    /// Spawn the bounded Agent Observatory projector and Git reconcile workers.
    pub(super) fn spawn_observatory_workers(
        &self,
        token: &CancellationToken,
    ) -> (Option<JoinHandle<()>>, Option<JoinHandle<()>>) {
        let projector = agent_observatory::spawn_projector(
            token.clone(),
            Arc::clone(&self.pool),
            self.config.agent_observatory.clone(),
            Arc::clone(&self.storage_state),
        );
        let git = agent_observatory::spawn_git_reconcile(
            token.clone(),
            Arc::clone(&self.pool),
            self.config.agent_observatory.clone(),
        );
        (projector, git)
    }

    /// Shared Agent Observatory SSE stream hub used by both HTTP streaming and
    /// MCP/REST status reporting.
    pub fn observatory_stream(&self) -> StreamHub {
        self.observatory_stream.clone()
    }

    pub fn observatory_state(&self) -> (&crate::config::AgentObservatoryConfig, StreamHub) {
        (
            &self.config.agent_observatory,
            self.observatory_stream.clone(),
        )
    }

    pub fn mcp_state(&self) -> mcp::AppState {
        mcp::AppState {
            service: self.service(),
            config: self.config.mcp.clone(),
            notifications_config: self.config.notifications.clone(),
            otlp_counters: Arc::clone(&self.otlp_counters),
            auth_policy: self.auth_policy.clone(),
            observability: Arc::clone(&self.observability),
            observatory_config: self.config.agent_observatory.clone(),
            observatory_stream: self.observatory_stream.clone(),
        }
    }
}
