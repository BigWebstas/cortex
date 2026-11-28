//! Read-only Agent Observatory doctor diagnostics (AO-100).
//!
//! Reports projector lag/health, Git observer health/overflow, OTLP signal
//! support, SSE stream bounds, embedded web/Aurora manifest revisions,
//! schema/projection mismatches, detail storage-budget pressure, and
//! deprecated/conflicting remote transcript-forward env settings.

use std::path::Path;

use serde::Serialize;

use crate::agent_observatory::{
    AGENT_OBSERVATORY_PROJECTION_VERSION, AGENT_OBSERVATORY_SCHEMA_VERSION,
};
use crate::app::agent_observatory_ops::ObservatoryStatusResponse;
use crate::runtime::RuntimeCore;
use crate::setup::{SetupStatus, check_transcript_forward_env_migration};

use super::{DoctorPhase, DoctorSection};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ObservatoryDoctorCheck {
    pub code: String,
    pub status: SetupStatus,
    pub detail: String,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObservatoryDoctorReport {
    pub checks: Vec<ObservatoryDoctorCheck>,
    pub warning_count: usize,
    pub error_count: usize,
    pub error: Option<String>,
}

impl ObservatoryDoctorReport {
    pub(super) fn error_count(&self) -> u64 {
        u64::try_from(self.error_count).unwrap_or(0) + u64::from(self.error.is_some())
    }

    pub(super) fn section(&self) -> DoctorSection {
        let mut phases = Vec::new();
        if let Some(error) = &self.error {
            phases.push(DoctorPhase::new(
                SetupStatus::Error,
                "observatory_status",
                error.clone(),
            ));
        }
        for check in &self.checks {
            let detail = match &check.remediation {
                Some(remediation) => format!("{} — remediation: {remediation}", check.detail),
                None => check.detail.clone(),
            };
            phases.push(DoctorPhase::new(
                check.status.clone(),
                check.code.clone(),
                detail,
            ));
        }
        DoctorSection::new("Observatory", phases)
    }
}

/// Evaluate Agent Observatory status and optional `.env` file into explicit,
/// read-only doctor checks with remediation guidance.
pub fn evaluate_observatory_doctor(
    status: &ObservatoryStatusResponse,
    env_path: Option<&Path>,
    manifest_stale_override: bool,
) -> ObservatoryDoctorReport {
    let mut checks = Vec::new();

    // 1. Enabled / disabled state.
    if status.enabled {
        checks.push(ObservatoryDoctorCheck {
            code: "agent_observatory_enabled".to_string(),
            status: SetupStatus::Ok,
            detail: format!(
                "enabled (schema={}, projection_version={})",
                status.schema_version, status.projection_version
            ),
            remediation: None,
        });
    } else {
        checks.push(ObservatoryDoctorCheck {
            code: "agent_observatory_disabled".to_string(),
            status: SetupStatus::Warn,
            detail: "Agent Observatory is disabled".to_string(),
            remediation: Some(
                "Set [agent_observatory] enabled = true or CORTEX_AGENT_OBSERVATORY_ENABLED=true and restart `cortex serve mcp`".to_string(),
            ),
        });
    }

    // 2. Schema and projection version alignment.
    if status.schema_version < AGENT_OBSERVATORY_SCHEMA_VERSION {
        checks.push(ObservatoryDoctorCheck {
            code: "schema_version_behind_target".to_string(),
            status: SetupStatus::Error,
            detail: format!(
                "database schema {} is behind required Agent Observatory schema {}",
                status.schema_version, AGENT_OBSERVATORY_SCHEMA_VERSION
            ),
            remediation: Some(
                "Upgrade and start `cortex serve mcp` against a backed-up database to apply pending migrations".to_string(),
            ),
        });
    } else if status.projection_version != AGENT_OBSERVATORY_PROJECTION_VERSION
        || status.projector.mismatched_projection_runs > 0
    {
        checks.push(ObservatoryDoctorCheck {
            code: "projection_version_mismatch".to_string(),
            status: SetupStatus::Error,
            detail: format!(
                "projection version mismatch (runtime={}, target={}, mismatched_runs={})",
                status.projection_version,
                AGENT_OBSERVATORY_PROJECTION_VERSION,
                status.projector.mismatched_projection_runs
            ),
            remediation: Some(
                "Run `POST /api/agent-observatory/backfill` with `source=all` to re-project runs onto the current projection version".to_string(),
            ),
        });
    } else {
        checks.push(ObservatoryDoctorCheck {
            code: "schema_projection_version".to_string(),
            status: SetupStatus::Ok,
            detail: format!(
                "schema={} (target>={}), projection_version={} (0 mismatched runs)",
                status.schema_version, AGENT_OBSERVATORY_SCHEMA_VERSION, status.projection_version
            ),
            remediation: None,
        });
    }

    // 3. Projector health & stopped state.
    if status.enabled {
        match status.projector.health.as_ref() {
            None => checks.push(ObservatoryDoctorCheck {
                code: "projector_stopped".to_string(),
                status: SetupStatus::Warn,
                detail: "projector enabled but has not recorded a health heartbeat".to_string(),
                remediation: Some(
                    "Verify `cortex serve mcp` is running and inspect `cortex agents status`"
                        .to_string(),
                ),
            }),
            Some(health) if health.status == "stopped" => checks.push(ObservatoryDoctorCheck {
                code: "projector_stopped".to_string(),
                status: SetupStatus::Warn,
                detail: format!("projector stopped ({})", health.detail),
                remediation: Some("Restart `cortex serve mcp` to resume projection".to_string()),
            }),
            Some(health) if !matches!(health.status.as_str(), "ok" | "healthy") => {
                checks.push(ObservatoryDoctorCheck {
                    code: "projector_unhealthy".to_string(),
                    status: SetupStatus::Error,
                    detail: format!(
                        "projector status={} attempts={} ({})",
                        health.status, health.attempts, health.detail
                    ),
                    remediation: Some(
                        "Inspect projector errors via `cortex agents status` and verify SQLite write health and storage budget".to_string(),
                    ),
                })
            }
            Some(health) => checks.push(ObservatoryDoctorCheck {
                code: "projector_health".to_string(),
                status: SetupStatus::Ok,
                detail: format!("projector {} ({})", health.status, health.detail),
                remediation: None,
            }),
        }
    }

    // 4. Projector lag across source cursors.
    let lagged: Vec<String> = status
        .projector
        .cursors
        .iter()
        .filter(|cursor| cursor.lag_rows > 0)
        .map(|cursor| format!("{}={}", cursor.source_name, cursor.lag_rows))
        .collect();
    if status.enabled && !lagged.is_empty() {
        checks.push(ObservatoryDoctorCheck {
            code: "projector_lagged".to_string(),
            status: SetupStatus::Warn,
            detail: format!("projector cursor lag detected: {}", lagged.join(", ")),
            remediation: Some(
                "Allow the projector to catch up or trigger bounded `POST /api/agent-observatory/backfill`".to_string(),
            ),
        });
    } else {
        checks.push(ObservatoryDoctorCheck {
            code: "projector_lag".to_string(),
            status: SetupStatus::Ok,
            detail: format!(
                "{} source cursors checked (lag_rows=0)",
                status.projector.cursors.len()
            ),
            remediation: None,
        });
    }

    // 5. Observatory detail storage budget.
    let detail_blocked = status
        .projector
        .storage_estimate
        .as_ref()
        .is_some_and(|estimate| estimate.detail_blocked)
        || status
            .projector
            .health
            .as_ref()
            .is_some_and(|health| health.detail.contains("storage_budget_blocked=true"));
    if detail_blocked {
        checks.push(ObservatoryDoctorCheck {
            code: "observatory_detail_storage_blocked".to_string(),
            status: SetupStatus::Warn,
            detail: "observatory detail writes blocked by storage budget (canonical log ingest unaffected; source cursors held)".to_string(),
            remediation: Some(
                "Run retention purge or raise `storage.max_db_size_mb` so detail storage drops below budget".to_string(),
            ),
        });
    }

    // 6. Git observer health and watcher/repository overflow.
    if !status.git_observer.enabled {
        checks.push(ObservatoryDoctorCheck {
            code: "git_observer".to_string(),
            status: SetupStatus::Skipped,
            detail: "Git observer disabled".to_string(),
            remediation: None,
        });
    } else {
        let overflow = status.git_observer.health.as_ref().is_some_and(|health| {
            health.detail.contains("overflow") || health.detail.contains("truncated")
        }) || (status.git_observer.max_repositories > 0
            && status.git_observer.repositories >= status.git_observer.max_repositories as u64);
        if overflow {
            checks.push(ObservatoryDoctorCheck {
                code: "git_observer_overflow".to_string(),
                status: SetupStatus::Warn,
                detail: format!(
                    "Git observer overflow or repository cap reached (repositories={}/{}, detail={})",
                    status.git_observer.repositories,
                    status.git_observer.max_repositories,
                    status
                        .git_observer
                        .health
                        .as_ref()
                        .map(|h| h.detail.as_str())
                        .unwrap_or("none")
                ),
                remediation: Some(
                    "Narrow `agent_observatory.git.roots`, raise `max_repositories`, or run `POST /api/agent-observatory/reconcile`".to_string(),
                ),
            });
        } else if let Some(health) = status
            .git_observer
            .health
            .as_ref()
            .filter(|h| !matches!(h.status.as_str(), "ok" | "healthy"))
        {
            checks.push(ObservatoryDoctorCheck {
                code: "git_observer_unhealthy".to_string(),
                status: SetupStatus::Error,
                detail: format!("Git observer status={} ({})", health.status, health.detail),
                remediation: Some(
                    "Verify configured `agent_observatory.git.roots` exist and are readable by the Cortex user".to_string(),
                ),
            });
        } else {
            checks.push(ObservatoryDoctorCheck {
                code: "git_observer".to_string(),
                status: SetupStatus::Ok,
                detail: format!(
                    "roots={}, repositories={}/{}, active_worktrees={}",
                    status.git_observer.roots_configured,
                    status.git_observer.repositories,
                    status.git_observer.max_repositories,
                    status.git_observer.active_worktrees
                ),
                remediation: None,
            });
        }
    }

    // 7. OTLP signal support.
    checks.push(ObservatoryDoctorCheck {
        code: "otlp_signals".to_string(),
        status: SetupStatus::Ok,
        detail: format!(
            "OTLP HTTP/protobuf enabled (/v1/logs 4 MiB, /v1/traces 8 MiB spans={}, /v1/metrics 8 MiB points={})",
            status.otlp.spans_count, status.otlp.metric_points_count
        ),
        remediation: None,
    });

    // 8. Stream bounds.
    let stream_full =
        status.stream.max_clients > 0 && status.stream.active_clients >= status.stream.max_clients;
    checks.push(ObservatoryDoctorCheck {
        code: if stream_full {
            "stream_clients_at_capacity"
        } else {
            "stream_bounds"
        }
        .to_string(),
        status: if stream_full {
            SetupStatus::Warn
        } else {
            SetupStatus::Ok
        },
        detail: format!(
            "clients={}/{}, client_queue={}, replay_limit={}, outbox_count={}, retention_secs={}",
            status.stream.active_clients,
            status.stream.max_clients,
            status.stream.client_queue,
            status.stream.replay_limit,
            status.stream.outbox_count,
            status.stream.outbox_retention_secs
        ),
        remediation: stream_full.then(|| {
            "Close idle `cortex agents watch` / browser SSE sessions or raise `agent_observatory.stream.max_clients`".to_string()
        }),
    });

    // 9. Embedded web/Aurora manifest revisions.
    let manifest_stale = manifest_stale_override
        || !status.web.embedded
        || status.web.source_revision.is_none()
        || status.web.aurora_revision.is_none()
        || status.web.next_version.is_none()
        || status.web.asset_count == 0;
    if !status.web.embedded {
        checks.push(ObservatoryDoctorCheck {
            code: "web_bundle_not_embedded".to_string(),
            status: SetupStatus::Warn,
            detail: "embedded web/Aurora bundle missing (/app routes return 503)".to_string(),
            remediation: Some(
                "Run `pnpm --dir web build` to generate `web/out/cortex-assets.json` and rebuild `cortex`".to_string(),
            ),
        });
    } else if manifest_stale {
        checks.push(ObservatoryDoctorCheck {
            code: "web_manifest_stale".to_string(),
            status: SetupStatus::Warn,
            detail: format!(
                "embedded web manifest incomplete or stale (source={:?}, aurora={:?}, next={:?}, assets={})",
                status.web.source_revision,
                status.web.aurora_revision,
                status.web.next_version,
                status.web.asset_count
            ),
            remediation: Some(
                "Rebuild the web bundle with `pnpm --dir web build` and recompile `cortex`"
                    .to_string(),
            ),
        });
    } else {
        checks.push(ObservatoryDoctorCheck {
            code: "web_bundle".to_string(),
            status: SetupStatus::Ok,
            detail: format!(
                "embedded assets={}, source={}, aurora={}, next={}",
                status.web.asset_count,
                status.web.source_revision.as_deref().unwrap_or("-"),
                status.web.aurora_revision.as_deref().unwrap_or("-"),
                status.web.next_version.as_deref().unwrap_or("-")
            ),
            remediation: None,
        });
    }

    // 10. Read-only remote transcript-forward environment check.
    if let Some(env_path) = env_path {
        let phase = check_transcript_forward_env_migration(env_path, false, false);
        let (code, remediation) = match phase.status {
            SetupStatus::Ok => ("transcript_forward_env", None),
            SetupStatus::Warn => (
                "legacy_transcript_forward_env",
                Some(format!(
                    "Replace {} with {} in .env (remote forwarding only; local session ingestion is unaffected)",
                    crate::heartbeat_agent::AI_TRANSCRIPT_FORWARD_LEGACY_ENV,
                    crate::heartbeat_agent::AI_TRANSCRIPT_FORWARD_ENV,
                )),
            ),
            SetupStatus::Error => (
                "conflicting_transcript_forward_env",
                Some(format!(
                    "Resolve conflicting {} vs {} values in .env (remote forwarding only; local session ingestion is unaffected)",
                    crate::heartbeat_agent::AI_TRANSCRIPT_FORWARD_LEGACY_ENV,
                    crate::heartbeat_agent::AI_TRANSCRIPT_FORWARD_ENV,
                )),
            ),
            SetupStatus::Skipped => ("transcript_forward_env", None),
        };
        checks.push(ObservatoryDoctorCheck {
            code: code.to_string(),
            status: phase.status,
            detail: phase.detail,
            remediation,
        });
    }

    let warning_count = checks
        .iter()
        .filter(|check| matches!(check.status, SetupStatus::Warn))
        .count();
    let error_count = checks
        .iter()
        .filter(|check| matches!(check.status, SetupStatus::Error))
        .count();

    ObservatoryDoctorReport {
        checks,
        warning_count,
        error_count,
        error: None,
    }
}

pub(super) async fn collect_observatory_report() -> ObservatoryDoctorReport {
    let env_path = crate::setup::cortex_home_dir()
        .ok()
        .map(|home| home.join(".env"));
    match RuntimeCore::load_query_only().await {
        Ok(runtime) => {
            let (config, stream) = runtime.observatory_state();
            match runtime
                .service()
                .observatory_status(config, stream.status())
                .await
            {
                Ok(status) => evaluate_observatory_doctor(&status, env_path.as_deref(), false),
                Err(error) => ObservatoryDoctorReport {
                    checks: Vec::new(),
                    warning_count: 0,
                    error_count: 0,
                    error: Some(error.to_string()),
                },
            }
        }
        Err(error) => ObservatoryDoctorReport {
            checks: Vec::new(),
            warning_count: 0,
            error_count: 0,
            error: Some(error.to_string()),
        },
    }
}

#[cfg(test)]
#[path = "observatory_tests.rs"]
mod tests;
