//! Agent Observatory status service assembly.

use serde::{Deserialize, Serialize};

use super::{CortexService, ServiceResult};
use crate::agent_observatory::stream::StreamHubStatus;
use crate::agent_observatory::{
    AGENT_OBSERVATORY_PROJECTION_VERSION, AGENT_OBSERVATORY_SCHEMA_VERSION,
};
use crate::config::AgentObservatoryConfig;
use crate::db::agent_observatory_budget::{
    ObservatoryStorageEstimate, estimate_observatory_storage, observatory_detail_budget_bytes,
};
use crate::db::agent_observatory_status::{
    OtlpSignalSnapshot, ProjectionCursorSnapshot, WorkerHealthSnapshot, read_observatory_db_status,
};
use crate::web_app::{self, WebBundleMetadata};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebBundleStatus {
    pub embedded: bool,
    pub source_revision: Option<String>,
    pub aurora_revision: Option<String>,
    pub next_version: Option<String>,
    pub asset_count: usize,
}

impl From<WebBundleMetadata> for WebBundleStatus {
    fn from(meta: WebBundleMetadata) -> Self {
        Self {
            embedded: meta.embedded,
            source_revision: meta.source_revision.map(str::to_owned),
            aurora_revision: meta.aurora_revision.map(str::to_owned),
            next_version: meta.next_version.map(str::to_owned),
            asset_count: meta.asset_count,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectorStatusSection {
    pub running: bool,
    pub poll_ms: u64,
    pub page_rows: usize,
    pub page_bytes: usize,
    pub health: Option<WorkerHealthSnapshot>,
    pub cursors: Vec<ProjectionCursorSnapshot>,
    #[serde(default)]
    pub storage_estimate: Option<ObservatoryStorageEstimate>,
    #[serde(default)]
    pub mismatched_projection_runs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitObserverStatusSection {
    pub enabled: bool,
    pub roots_configured: usize,
    pub max_repositories: usize,
    pub reconcile_interval_secs: u64,
    pub repositories: u64,
    pub active_worktrees: u64,
    pub removed_worktrees: u64,
    pub health: Option<WorkerHealthSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamStatusSection {
    pub active_clients: usize,
    pub max_clients: usize,
    pub client_queue: usize,
    pub replay_limit: usize,
    pub outbox_retention_secs: u64,
    pub max_event_bytes: usize,
    pub outbox_oldest_id: Option<String>,
    pub outbox_latest_id: Option<String>,
    pub outbox_count: u64,
}

/// Exact OpenAPI `Status` payload (`additionalProperties: false`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ObservatoryStatusResponse {
    pub enabled: bool,
    pub schema_version: i64,
    pub projection_version: u32,
    pub projector: ProjectorStatusSection,
    pub git_observer: GitObserverStatusSection,
    pub stream: StreamStatusSection,
    pub otlp: OtlpSignalSnapshot,
    pub web: WebBundleStatus,
    pub warnings: Vec<String>,
}

impl CortexService {
    pub async fn observatory_status(
        &self,
        config: &AgentObservatoryConfig,
        stream: StreamHubStatus,
    ) -> ServiceResult<ObservatoryStatusResponse> {
        let detail_budget = observatory_detail_budget_bytes(&self.storage);
        let (db, storage_estimate) = self
            .run_db("observatory.status", move |pool| {
                let db = read_observatory_db_status(pool)?;
                let estimate = estimate_observatory_storage(pool, detail_budget)?;
                Ok((db, estimate))
            })
            .await?;
        let web = WebBundleStatus::from(web_app::bundle_metadata());

        let mut warnings = Vec::new();
        if !config.enabled {
            warnings.push("agent_observatory_disabled".to_string());
        }
        if db.schema_version < AGENT_OBSERVATORY_SCHEMA_VERSION {
            warnings.push("schema_version_behind_target".to_string());
        }
        if db.mismatched_projection_runs > 0 {
            warnings.push("projection_version_mismatch".to_string());
        }
        if config.enabled
            && db
                .projector_health
                .as_ref()
                .is_none_or(|health| health.status == "stopped")
        {
            warnings.push("projector_stopped".to_string());
        }
        if db
            .projector_health
            .as_ref()
            .is_some_and(|health| !matches!(health.status.as_str(), "ok" | "healthy" | "stopped"))
        {
            warnings.push("projector_unhealthy".to_string());
        }
        if config.enabled && db.cursors.iter().any(|cursor| cursor.lag_rows > 0) {
            warnings.push("projector_lagged".to_string());
        }
        if storage_estimate.detail_blocked
            || db
                .projector_health
                .as_ref()
                .is_some_and(|health| health.detail.contains("storage_budget_blocked=true"))
        {
            warnings.push("observatory_detail_storage_blocked".to_string());
        }
        if db
            .git_health
            .as_ref()
            .is_some_and(|health| health.status != "ok" && health.status != "healthy")
        {
            warnings.push("git_observer_unhealthy".to_string());
        }
        if db.git_health.as_ref().is_some_and(|health| {
            health.detail.contains("overflow") || health.detail.contains("truncated")
        }) || (config.git.enabled
            && config.git.max_repositories > 0
            && db.git_topology.repositories >= config.git.max_repositories as u64)
        {
            warnings.push("git_observer_overflow".to_string());
        }
        if stream.max_clients > 0 && stream.active_clients >= stream.max_clients {
            warnings.push("stream_clients_at_capacity".to_string());
        }
        if !web.embedded {
            warnings.push("web_bundle_not_embedded".to_string());
        } else if web.source_revision.is_none()
            || web.aurora_revision.is_none()
            || web.next_version.is_none()
            || web.asset_count == 0
        {
            warnings.push("web_manifest_stale".to_string());
        }

        Ok(ObservatoryStatusResponse {
            enabled: config.enabled,
            schema_version: db.schema_version,
            projection_version: AGENT_OBSERVATORY_PROJECTION_VERSION,
            projector: ProjectorStatusSection {
                running: config.enabled,
                poll_ms: config.projector_poll_ms,
                page_rows: config.projector_page_rows,
                page_bytes: config.projector_page_bytes,
                health: db.projector_health,
                cursors: db.cursors,
                storage_estimate: Some(storage_estimate),
                mismatched_projection_runs: db.mismatched_projection_runs,
            },
            git_observer: GitObserverStatusSection {
                enabled: config.enabled && config.git.enabled,
                roots_configured: config.git.roots.len(),
                max_repositories: config.git.max_repositories,
                reconcile_interval_secs: config.git.reconcile_interval_secs,
                repositories: db.git_topology.repositories,
                active_worktrees: db.git_topology.active_worktrees,
                removed_worktrees: db.git_topology.removed_worktrees,
                health: db.git_health,
            },
            stream: StreamStatusSection {
                active_clients: stream.active_clients,
                max_clients: stream.max_clients,
                client_queue: stream.client_queue,
                replay_limit: stream.replay_limit,
                outbox_retention_secs: stream.outbox_retention_secs,
                max_event_bytes: stream.max_event_bytes,
                outbox_oldest_id: db.outbox.oldest_id,
                outbox_latest_id: db.outbox.latest_id,
                outbox_count: db.outbox.count,
            },
            otlp: db.otlp,
            web,
            warnings,
        })
    }
}
