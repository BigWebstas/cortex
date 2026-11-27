//! Bounded background workers for Agent Observatory admin reconcile and backfill jobs.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::Result;
use rusqlite::params;
use tokio_util::sync::CancellationToken;

use super::super::projector::{project_agent_source, project_log_row};
use super::{
    BackfillJobStatus, BackfillSource, BackfillStoredState, ValidatedBackfillRequest, now_rfc3339,
};
use crate::app::CortexService;
use crate::config::AgentObservatoryGitConfig;
use crate::db::agent_observatory::{AgentSourceKind, page_agent_sources};
use crate::db::{
    DbPool, finish_maintenance_job, page_agent_projection_logs, update_maintenance_job_progress,
};
use crate::git_observer::discovery::{DiscoveryOptions, discover_repositories};
use crate::git_observer::reconcile::{ReconcileOptions, reconcile_one_repository};

const BACKFILL_CHUNK_ROWS: usize = 250;

fn local_hostname() -> String {
    std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "localhost".to_string())
}

pub(super) async fn run_reconcile_job(
    service: CortexService,
    git_config: AgentObservatoryGitConfig,
    job_id: i64,
    target_path: Option<String>,
    dry_run: bool,
) {
    let paths: Vec<PathBuf> = if let Some(path) = target_path {
        vec![PathBuf::from(path)]
    } else if !git_config.roots.is_empty() {
        let roots = git_config
            .roots
            .iter()
            .map(PathBuf::from)
            .collect::<Vec<_>>();
        let options = DiscoveryOptions {
            max_depth: git_config.max_depth,
            max_repositories: git_config.max_repositories,
        };
        match tokio::task::spawn_blocking(move || discover_repositories(&roots, options)).await {
            Ok(report) => report.repositories,
            Err(error) => {
                finish_reconcile_error(&service, job_id, &error.to_string()).await;
                return;
            }
        }
    } else {
        Vec::new()
    };

    let targeted = paths.len();
    let mut reconciled = 0usize;
    let mut warnings = 0usize;
    if !dry_run {
        let options = ReconcileOptions {
            hostname: local_hostname(),
            command_timeout: Duration::from_millis(git_config.command_timeout_ms),
            max_commits_per_transition: git_config.max_commits_per_transition,
            store_changed_paths: git_config.store_changed_paths,
            store_author_name: git_config.store_author_name,
            store_author_email_hash: git_config.store_author_email_hash,
        };
        let observed_at = now_rfc3339();
        let pool = service.db_pool();
        for path in paths {
            match reconcile_one_repository(&pool, &path, &options, &observed_at).await {
                Ok(report) => {
                    reconciled += usize::from(report.topology.is_some());
                    warnings += report.warnings.len();
                }
                Err(error) => {
                    tracing::warn!(%error, "admin agent_observatory reconcile failed for repository");
                    warnings += 1;
                }
            }
        }
    }

    let payload = serde_json::json!({
        "dry_run": dry_run,
        "repositories_targeted": targeted,
        "reconciled": reconciled,
        "warnings": warnings,
        "finished_at": now_rfc3339(),
    })
    .to_string();
    let _ = service
        .run_db("observatory.reconcile.finish", move |pool| {
            finish_maintenance_job(pool, job_id, "done", &payload)
        })
        .await;
}

async fn finish_reconcile_error(service: &CortexService, job_id: i64, detail: &str) {
    let payload = serde_json::json!({
        "error": detail,
        "finished_at": now_rfc3339(),
    })
    .to_string();
    let _ = service
        .run_db("observatory.reconcile.fail", move |pool| {
            finish_maintenance_job(pool, job_id, "failed", &payload)
        })
        .await;
}

pub(super) async fn run_backfill_job(
    service: CortexService,
    job_id: i64,
    request: ValidatedBackfillRequest,
    mut state: BackfillStoredState,
    cancel: CancellationToken,
) {
    state.started_at = Some(now_rfc3339());
    if cancel.is_cancelled() {
        finalize_cancelled(&service, job_id, &mut state).await;
        return;
    }
    state.status = BackfillJobStatus::Running;
    let sources = expand_sources(request.source);

    let count_sources = sources.clone();
    let from_id = request.from_id;
    let until_id = request.until_id;
    let total = match service
        .run_db("observatory.backfill.count", move |pool| {
            count_rows_in_range(pool, &count_sources, from_id, until_id)
        })
        .await
    {
        Ok(total) => total,
        Err(error) => {
            finalize_failed(&service, job_id, &mut state, "backfill count failed").await;
            tracing::warn!(%error, job_id, "observatory backfill count failed");
            return;
        }
    };
    state.total = Some(total);
    persist_running(&service, job_id, &state).await;

    if request.dry_run {
        if cancel.is_cancelled() {
            finalize_cancelled(&service, job_id, &mut state).await;
            return;
        }
        state.processed = total;
        finalize_completed(&service, job_id, &mut state).await;
        return;
    }

    for source in sources {
        let mut cursor = request.from_id.map_or(0, |id| id.saturating_sub(1));
        let mut llm_cursor = String::new();
        loop {
            if cancel.is_cancelled() {
                finalize_cancelled(&service, job_id, &mut state).await;
                return;
            }
            let step_cursor = cursor;
            let step_llm = llm_cursor.clone();
            let outcome = service
                .run_db("observatory.backfill.chunk", move |pool| {
                    process_source_chunk(pool, source, step_cursor, &step_llm, request.until_id)
                })
                .await;
            match outcome {
                Ok(chunk) => {
                    state.processed = state.processed.saturating_add(chunk.processed);
                    cursor = chunk.next_numeric_cursor;
                    llm_cursor = chunk.next_llm_cursor;
                    if cancel.is_cancelled() {
                        finalize_cancelled(&service, job_id, &mut state).await;
                        return;
                    }
                    persist_running(&service, job_id, &state).await;
                    if chunk.done {
                        break;
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, job_id, "observatory backfill chunk failed");
                    finalize_failed(&service, job_id, &mut state, "backfill processing failed")
                        .await;
                    return;
                }
            }
        }
    }

    finalize_completed(&service, job_id, &mut state).await;
}

fn expand_sources(source: BackfillSource) -> Vec<BackfillSource> {
    match source {
        BackfillSource::All => vec![
            BackfillSource::Logs,
            BackfillSource::McpEvents,
            BackfillSource::HookEvents,
            BackfillSource::SkillEvents,
            BackfillSource::LlmInvocations,
            BackfillSource::OtelSpans,
            BackfillSource::OtelMetricPoints,
            BackfillSource::RepositoryObservations,
        ],
        other => vec![other],
    }
}

fn count_rows_in_range(
    pool: &DbPool,
    sources: &[BackfillSource],
    from_id: Option<i64>,
    until_id: Option<i64>,
) -> Result<u64> {
    let conn = pool.get()?;
    let mut total = 0u64;
    for source in sources {
        let count: i64 = match source {
            BackfillSource::LlmInvocations => conn.query_row(
                "SELECT COUNT(*) FROM llm_invocations WHERE finished_at IS NOT NULL",
                [],
                |row| row.get(0),
            )?,
            other => {
                let table = numeric_table(*other);
                let min_id = from_id.unwrap_or(0);
                match until_id {
                    Some(max_id) => {
                        let sql =
                            format!("SELECT COUNT(*) FROM {table} WHERE id >= ?1 AND id <= ?2");
                        conn.query_row(&sql, params![min_id, max_id], |row| row.get(0))?
                    }
                    None => {
                        let sql = format!("SELECT COUNT(*) FROM {table} WHERE id >= ?1");
                        conn.query_row(&sql, [min_id], |row| row.get(0))?
                    }
                }
            }
        };
        total = total.saturating_add(u64::try_from(count.max(0)).unwrap_or(0));
    }
    Ok(total)
}

fn numeric_table(source: BackfillSource) -> &'static str {
    match source {
        BackfillSource::Logs => "logs",
        BackfillSource::McpEvents => "ai_mcp_events",
        BackfillSource::HookEvents => "ai_hook_events",
        BackfillSource::SkillEvents => "ai_skill_events",
        BackfillSource::OtelSpans => "otel_spans",
        BackfillSource::OtelMetricPoints => "otel_metric_points",
        BackfillSource::RepositoryObservations => "repository_observations",
        BackfillSource::LlmInvocations | BackfillSource::All => unreachable!(),
    }
}

struct ChunkStep {
    processed: u64,
    next_numeric_cursor: i64,
    next_llm_cursor: String,
    done: bool,
}

fn process_source_chunk(
    pool: &DbPool,
    source: BackfillSource,
    after_numeric: i64,
    after_llm: &str,
    until_id: Option<i64>,
) -> Result<ChunkStep> {
    if source == BackfillSource::Logs {
        let rows = page_agent_projection_logs(pool, after_numeric, BACKFILL_CHUNK_ROWS)?;
        if rows.is_empty() {
            return Ok(ChunkStep {
                processed: 0,
                next_numeric_cursor: after_numeric,
                next_llm_cursor: after_llm.to_string(),
                done: true,
            });
        }
        let mut processed = 0u64;
        let mut cursor = after_numeric;
        for row in rows {
            if until_id.is_some_and(|max_id| row.id > max_id) {
                return Ok(ChunkStep {
                    processed,
                    next_numeric_cursor: cursor,
                    next_llm_cursor: after_llm.to_string(),
                    done: true,
                });
            }
            let _ = project_log_row(pool, &row)?;
            processed += 1;
            cursor = row.id;
            if until_id == Some(row.id) {
                return Ok(ChunkStep {
                    processed,
                    next_numeric_cursor: cursor,
                    next_llm_cursor: after_llm.to_string(),
                    done: true,
                });
            }
        }
        return Ok(ChunkStep {
            processed,
            next_numeric_cursor: cursor,
            next_llm_cursor: after_llm.to_string(),
            done: false,
        });
    }

    let kind = match source {
        BackfillSource::McpEvents => AgentSourceKind::Mcp,
        BackfillSource::HookEvents => AgentSourceKind::Hook,
        BackfillSource::SkillEvents => AgentSourceKind::Skill,
        BackfillSource::LlmInvocations => AgentSourceKind::Llm,
        BackfillSource::OtelSpans => AgentSourceKind::OtelSpan,
        BackfillSource::OtelMetricPoints => AgentSourceKind::OtelMetric,
        BackfillSource::RepositoryObservations => AgentSourceKind::RepositoryObservation,
        BackfillSource::Logs | BackfillSource::All => unreachable!(),
    };
    let after = if kind == AgentSourceKind::Llm {
        after_llm.to_string()
    } else if after_numeric > 0 {
        after_numeric.to_string()
    } else {
        String::new()
    };
    let page = page_agent_sources(pool, kind, &after, BACKFILL_CHUNK_ROWS)?;
    if page.records.is_empty() {
        return Ok(ChunkStep {
            processed: 0,
            next_numeric_cursor: after_numeric,
            next_llm_cursor: after_llm.to_string(),
            done: true,
        });
    }
    let mut processed = 0u64;
    let mut next_numeric = after_numeric;
    let mut next_llm = after_llm.to_string();
    for record in page.records {
        let next = record.next_cursor();
        if kind != AgentSourceKind::Llm {
            let numeric = next.parse::<i64>()?;
            if until_id.is_some_and(|max_id| numeric > max_id) {
                return Ok(ChunkStep {
                    processed,
                    next_numeric_cursor: next_numeric,
                    next_llm_cursor: next_llm,
                    done: true,
                });
            }
            next_numeric = numeric;
        } else {
            next_llm = next;
        }
        let _ = project_agent_source(pool, &record)?;
        processed += 1;
        if kind != AgentSourceKind::Llm && until_id == Some(next_numeric) {
            return Ok(ChunkStep {
                processed,
                next_numeric_cursor: next_numeric,
                next_llm_cursor: next_llm,
                done: true,
            });
        }
    }
    Ok(ChunkStep {
        processed,
        next_numeric_cursor: next_numeric,
        next_llm_cursor: next_llm,
        done: false,
    })
}

async fn persist_running(service: &CortexService, job_id: i64, state: &BackfillStoredState) {
    if let Ok(encoded) = serde_json::to_string(state) {
        let _ = service
            .run_db("observatory.backfill.progress", move |pool| {
                let _ = update_maintenance_job_progress(pool, job_id, &encoded);
                Ok(())
            })
            .await;
    }
}

async fn finalize_completed(service: &CortexService, job_id: i64, state: &mut BackfillStoredState) {
    state.status = BackfillJobStatus::Completed;
    state.finished_at = Some(now_rfc3339());
    if let Ok(encoded) = serde_json::to_string(state) {
        let _ = service
            .run_db("observatory.backfill.complete", move |pool| {
                finish_maintenance_job(pool, job_id, "done", &encoded)
            })
            .await;
    }
}

async fn finalize_cancelled(service: &CortexService, job_id: i64, state: &mut BackfillStoredState) {
    state.status = BackfillJobStatus::Cancelled;
    state.finished_at = Some(now_rfc3339());
    if let Ok(encoded) = serde_json::to_string(state) {
        let _ = service
            .run_db("observatory.backfill.cancelled", move |pool| {
                finish_maintenance_job(pool, job_id, "failed", &encoded)
            })
            .await;
    }
}

async fn finalize_failed(
    service: &CortexService,
    job_id: i64,
    state: &mut BackfillStoredState,
    message: &str,
) {
    state.status = BackfillJobStatus::Failed;
    state.error = Some(message.to_string());
    state.finished_at = Some(now_rfc3339());
    if let Ok(encoded) = serde_json::to_string(state) {
        let _ = service
            .run_db("observatory.backfill.failed", move |pool| {
                finish_maintenance_job(pool, job_id, "failed", &encoded)
            })
            .await;
    }
}
