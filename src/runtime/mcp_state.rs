//! MCP state and shared Agent Observatory stream hub accessors on [`RuntimeCore`].

use std::sync::Arc;

use crate::agent_observatory::stream::StreamHub;
use crate::config::AgentObservatoryConfig;
use crate::db::{self, DbPool, ObservatoryRetentionOptions};
use crate::mcp;

use super::RuntimeCore;

/// Run one bounded Agent Observatory retention purge tick inside the hourly
/// maintenance pass. Failures are logged and never abort canonical log retention.
pub(super) fn run_observatory_retention_tick(
    pool: &DbPool,
    config: &AgentObservatoryConfig,
    chunk_size: usize,
) -> usize {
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
