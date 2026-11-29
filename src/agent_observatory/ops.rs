//! Single-flight admin reconcile and backfill operations for Agent Observatory.

use std::sync::Arc;

use chrono::{SecondsFormat, Utc};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::app::{CortexService, ServiceError, ServiceResult};
use crate::config::AgentObservatoryGitConfig;
use crate::db::{
    finish_maintenance_job, get_maintenance_job, insert_maintenance_job_with_result,
    update_maintenance_job_progress,
};

#[path = "ops_worker.rs"]
mod worker;

pub(crate) const RECONCILE_JOB_KIND: &str = "agent_observatory_reconcile";
pub(crate) const BACKFILL_JOB_KIND: &str = "agent_observatory_backfill_op";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReconcileRequest {
    pub repository_id: Option<String>,
    pub all: Option<bool>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileTarget {
    Repository(i64),
    All,
}

impl ReconcileRequest {
    pub fn validate(&self) -> Result<ReconcileTarget, ServiceError> {
        match (&self.repository_id, self.all) {
            (Some(raw), None) => {
                let id = parse_positive_id(raw)?;
                Ok(ReconcileTarget::Repository(id))
            }
            (None, Some(true)) => Ok(ReconcileTarget::All),
            _ => Err(ServiceError::InvalidInput("invalid_query".into())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackfillSource {
    Logs,
    McpEvents,
    HookEvents,
    SkillEvents,
    LlmInvocations,
    OtelSpans,
    OtelMetricPoints,
    RepositoryObservations,
    All,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackfillRequest {
    pub source: BackfillSource,
    pub from_id: Option<String>,
    pub until_id: Option<String>,
    #[serde(default)]
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct ValidatedBackfillRequest {
    pub source: BackfillSource,
    pub from_id: Option<i64>,
    pub until_id: Option<i64>,
    pub dry_run: bool,
}

impl BackfillRequest {
    pub(crate) fn validate(&self) -> Result<ValidatedBackfillRequest, ServiceError> {
        let from_id = self
            .from_id
            .as_deref()
            .map(parse_non_negative_id)
            .transpose()?;
        let until_id = self
            .until_id
            .as_deref()
            .map(parse_non_negative_id)
            .transpose()?;
        if let (Some(from), Some(until)) = (from_id, until_id)
            && from > until
        {
            return Err(ServiceError::InvalidInput("invalid_query".into()));
        }
        Ok(ValidatedBackfillRequest {
            source: self.source,
            from_id,
            until_id,
            dry_run: self.dry_run,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackfillJobStatus {
    Accepted,
    Running,
    CancelRequested,
    Cancelled,
    Completed,
    Failed,
}

impl BackfillJobStatus {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Cancelled | Self::Completed | Self::Failed)
    }

    pub fn is_restartable(self) -> bool {
        matches!(self, Self::Cancelled | Self::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AcceptedJob {
    pub job_id: String,
    pub status: &'static str,
}

/// Exact OpenAPI `BackfillJob` response shape (`additionalProperties: false`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackfillJobResponse {
    pub job_id: String,
    pub source: BackfillSource,
    pub from_id: Option<String>,
    pub until_id: Option<String>,
    pub status: BackfillJobStatus,
    pub processed: u64,
    pub total: Option<u64>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    pub restart_of_job_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct BackfillStoredState {
    pub source: BackfillSource,
    pub from_id: Option<String>,
    pub until_id: Option<String>,
    pub dry_run: bool,
    pub status: BackfillJobStatus,
    pub processed: u64,
    pub total: Option<u64>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub error: Option<String>,
    pub restart_of_job_id: Option<String>,
}

impl BackfillStoredState {
    pub(crate) fn into_response(self, job_id: i64) -> BackfillJobResponse {
        BackfillJobResponse {
            job_id: job_id.to_string(),
            source: self.source,
            from_id: self.from_id,
            until_id: self.until_id,
            status: self.status,
            processed: self.processed,
            total: self.total,
            created_at: self.created_at,
            started_at: self.started_at,
            finished_at: self.finished_at,
            error: self.error,
            restart_of_job_id: self.restart_of_job_id,
        }
    }
}

#[derive(Debug, Clone)]
struct ActiveBackfill {
    job_id: i64,
    cancel: CancellationToken,
}

#[cfg(test)]
pub(crate) type TestGate = Arc<tokio::sync::Notify>;

/// Process- or router-scoped single-flight coordinator for Observatory admin jobs.
#[derive(Clone)]
pub struct ObservatoryOps {
    reconcile_permit: Arc<Semaphore>,
    backfill_permit: Arc<Semaphore>,
    active_backfill: Arc<Mutex<Option<ActiveBackfill>>>,
    #[cfg(test)]
    backfill_hold: Arc<Mutex<Option<(TestGate, TestGate)>>>,
    #[cfg(test)]
    reconcile_hold: Arc<Mutex<Option<(TestGate, TestGate)>>>,
}

impl Default for ObservatoryOps {
    fn default() -> Self {
        Self::new()
    }
}

impl ObservatoryOps {
    pub fn new() -> Self {
        Self {
            reconcile_permit: Arc::new(Semaphore::new(1)),
            backfill_permit: Arc::new(Semaphore::new(1)),
            active_backfill: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            backfill_hold: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            reconcile_hold: Arc::new(Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_backfill_gate(&self, entered: TestGate, release: TestGate) {
        *self.backfill_hold.lock() = Some((entered, release));
    }

    #[cfg(test)]
    pub(crate) fn set_reconcile_gate(&self, entered: TestGate, release: TestGate) {
        *self.reconcile_hold.lock() = Some((entered, release));
    }

    pub async fn start_reconcile(
        &self,
        service: &CortexService,
        git_config: AgentObservatoryGitConfig,
        request: ReconcileRequest,
    ) -> ServiceResult<AcceptedJob> {
        let target = request.validate()?;
        let target_path = match target {
            ReconcileTarget::Repository(id) => {
                let repo = service.observatory_repository(id).await?;
                Some(repo.primary_path)
            }
            ReconcileTarget::All => None,
        };
        let permit = Arc::clone(&self.reconcile_permit)
            .try_acquire_owned()
            .map_err(|_| ServiceError::Conflict("operation_in_progress".into()))?;
        let now = now_rfc3339();
        let initial = serde_json::json!({
            "target": match target {
                ReconcileTarget::Repository(id) => id.to_string(),
                ReconcileTarget::All => "all".to_string(),
            },
            "dry_run": request.dry_run,
            "status": "accepted",
            "created_at": now,
        })
        .to_string();
        let job_id = service
            .run_db("observatory.reconcile.insert", move |pool| {
                insert_maintenance_job_with_result(pool, RECONCILE_JOB_KIND, &initial)
            })
            .await?;

        let worker_service = service.clone();
        #[cfg(test)]
        let gate = self.reconcile_hold.lock().take();
        tokio::spawn(async move {
            let _permit: OwnedSemaphorePermit = permit;
            #[cfg(test)]
            if let Some((entered, release)) = gate {
                entered.notify_waiters();
                release.notified().await;
            }
            worker::run_reconcile_job(
                worker_service,
                git_config,
                job_id,
                target_path,
                request.dry_run,
            )
            .await;
        });

        Ok(AcceptedJob {
            job_id: job_id.to_string(),
            status: "accepted",
        })
    }

    pub async fn start_backfill(
        &self,
        service: &CortexService,
        request: BackfillRequest,
        restart_of_job_id: Option<String>,
    ) -> ServiceResult<AcceptedJob> {
        let validated = request.validate()?;
        let permit = Arc::clone(&self.backfill_permit)
            .try_acquire_owned()
            .map_err(|_| ServiceError::Conflict("operation_in_progress".into()))?;

        let state = BackfillStoredState {
            source: validated.source,
            from_id: validated.from_id.map(|id| id.to_string()),
            until_id: validated.until_id.map(|id| id.to_string()),
            dry_run: validated.dry_run,
            status: BackfillJobStatus::Accepted,
            processed: 0,
            total: None,
            created_at: now_rfc3339(),
            started_at: None,
            finished_at: None,
            error: None,
            restart_of_job_id,
        };
        let encoded = serde_json::to_string(&state)
            .map_err(|err| ServiceError::Internal(anyhow::anyhow!(err)))?;
        let job_id = service
            .run_db("observatory.backfill.insert", move |pool| {
                insert_maintenance_job_with_result(pool, BACKFILL_JOB_KIND, &encoded)
            })
            .await?;

        let cancel = CancellationToken::new();
        *self.active_backfill.lock() = Some(ActiveBackfill {
            job_id,
            cancel: cancel.clone(),
        });

        let ops = self.clone();
        let worker_service = service.clone();
        #[cfg(test)]
        let gate = self.backfill_hold.lock().take();
        tokio::spawn(async move {
            let _permit: OwnedSemaphorePermit = permit;
            #[cfg(test)]
            if let Some((entered, release)) = gate {
                entered.notify_waiters();
                release.notified().await;
            }
            worker::run_backfill_job(worker_service, job_id, validated, state, cancel).await;
            let mut active = ops.active_backfill.lock();
            if active.as_ref().is_some_and(|entry| entry.job_id == job_id) {
                *active = None;
            }
        });

        Ok(AcceptedJob {
            job_id: job_id.to_string(),
            status: "accepted",
        })
    }

    pub async fn get_backfill(
        &self,
        service: &CortexService,
        job_id: i64,
    ) -> ServiceResult<BackfillJobResponse> {
        let state = load_backfill_state(service, job_id).await?;
        Ok(state.into_response(job_id))
    }

    pub async fn cancel_backfill(
        &self,
        service: &CortexService,
        job_id: i64,
    ) -> ServiceResult<BackfillJobResponse> {
        let mut state = load_backfill_state(service, job_id).await?;
        if state.status.is_terminal() {
            return Err(ServiceError::Conflict("job_already_finished".into()));
        }
        let active_cancel = self
            .active_backfill
            .lock()
            .as_ref()
            .filter(|entry| entry.job_id == job_id)
            .map(|entry| entry.cancel.clone());
        if let Some(cancel) = active_cancel {
            state.status = BackfillJobStatus::CancelRequested;
            let encoded = serde_json::to_string(&state)
                .map_err(|err| ServiceError::Internal(anyhow::anyhow!(err)))?;
            service
                .run_db("observatory.backfill.cancel_request", move |pool| {
                    let _ = update_maintenance_job_progress(pool, job_id, &encoded);
                    Ok(())
                })
                .await?;
            cancel.cancel();
            return Ok(state.into_response(job_id));
        }
        // No live worker owns this job (e.g. process restarted mid-job).
        state.status = BackfillJobStatus::Cancelled;
        state.finished_at = Some(now_rfc3339());
        let encoded = serde_json::to_string(&state)
            .map_err(|err| ServiceError::Internal(anyhow::anyhow!(err)))?;
        service
            .run_db("observatory.backfill.cancel_orphan", move |pool| {
                finish_maintenance_job(pool, job_id, "failed", &encoded)
            })
            .await?;
        Ok(state.into_response(job_id))
    }

    pub async fn restart_backfill(
        &self,
        service: &CortexService,
        job_id: i64,
    ) -> ServiceResult<AcceptedJob> {
        let state = load_backfill_state(service, job_id).await?;
        if !state.status.is_restartable() {
            return Err(ServiceError::Conflict("job_not_restartable".into()));
        }
        let request = BackfillRequest {
            source: state.source,
            from_id: state.from_id,
            until_id: state.until_id,
            dry_run: state.dry_run,
        };
        self.start_backfill(service, request, Some(job_id.to_string()))
            .await
    }
}

async fn load_backfill_state(
    service: &CortexService,
    job_id: i64,
) -> ServiceResult<BackfillStoredState> {
    service
        .run_db("observatory.backfill.get", move |pool| {
            let job = get_maintenance_job(pool, job_id)?
                .filter(|job| job.kind == BACKFILL_JOB_KIND)
                .ok_or_else(|| anyhow::anyhow!(ServiceError::NotFound("job_not_found".into())))?;
            let raw = job
                .result_json
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("backfill job missing state payload"))?;
            let state: BackfillStoredState = serde_json::from_str(raw)?;
            Ok(state)
        })
        .await
}

pub(crate) fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn parse_positive_id(raw: &str) -> Result<i64, ServiceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServiceError::InvalidInput("invalid_query".into()));
    }
    let parsed = trimmed
        .parse::<i64>()
        .map_err(|_| ServiceError::InvalidInput("invalid_query".into()))?;
    if parsed <= 0 {
        return Err(ServiceError::InvalidInput("invalid_query".into()));
    }
    Ok(parsed)
}

fn parse_non_negative_id(raw: &str) -> Result<i64, ServiceError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServiceError::InvalidInput("invalid_query".into()));
    }
    trimmed
        .parse::<i64>()
        .map_err(|_| ServiceError::InvalidInput("invalid_query".into()))
}
