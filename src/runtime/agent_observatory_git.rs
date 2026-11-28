//! Bounded, cancellable Agent Observatory Git reconcile worker.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::AgentObservatoryConfig;
use crate::db::DbPool;
use crate::db::agent_observatory::{advance_projection_cursor, projection_cursor};
use crate::git_observer::discovery::{DiscoveryOptions, discover_repositories};
use crate::git_observer::reconcile::{ReconcileOptions, reconcile_one_repository};
use crate::hostname::local_hostname;

use super::record_health_blocking;

/// A repository-round-robin checkpoint. Reconciliation itself commits its
/// topology, commit, and observation snapshot atomically. This cursor is
/// deliberately advanced only after that transaction succeeds, so a crash may
/// replay one repository but can never skip it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct GitReconcileCursor {
    #[serde(default)]
    pub(super) after_repository: Option<String>,
}

pub(super) fn decode_git_reconcile_cursor(raw: &str) -> anyhow::Result<GitReconcileCursor> {
    if raw.is_empty() {
        return Ok(GitReconcileCursor::default());
    }
    serde_json::from_str(raw).map_err(Into::into)
}

pub(super) fn encode_git_reconcile_cursor(repository: &str) -> String {
    serde_json::to_string(&GitReconcileCursor {
        after_repository: Some(repository.to_string()),
    })
    .expect("Git reconcile cursor serialization cannot fail")
}

/// Load the durable Git cursor, replacing malformed legacy state with the
/// canonical initial cursor before returning. The decode error is returned as
/// metadata so the caller can report the repair once without retrying the same
/// corrupt value on every reconcile interval.
pub(super) fn load_git_reconcile_cursor(
    pool: &DbPool,
) -> anyhow::Result<(GitReconcileCursor, Option<anyhow::Error>)> {
    let raw = projection_cursor(pool, "git")?;
    match decode_git_reconcile_cursor(&raw) {
        Ok(cursor) => Ok((cursor, None)),
        Err(decode_error) => {
            advance_projection_cursor(pool, "git", "").map_err(|repair_error| {
                anyhow::anyhow!(
                    "failed to reset malformed Git cursor ({decode_error}): {repair_error}"
                )
            })?;
            Ok((GitReconcileCursor::default(), Some(decode_error)))
        }
    }
}

pub(super) fn next_repository_index(
    repositories: &[PathBuf],
    cursor: &GitReconcileCursor,
) -> Option<usize> {
    if repositories.is_empty() {
        return None;
    }
    cursor
        .after_repository
        .as_deref()
        .and_then(|after| {
            repositories
                .iter()
                .position(|path| path.display().to_string().as_str() > after)
        })
        .or(Some(0))
}

fn expand_root(root: &str) -> PathBuf {
    root.strip_prefix("~/").map_or_else(
        || PathBuf::from(root),
        |suffix| {
            crate::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/nonexistent"))
                .join(suffix)
        },
    )
}

pub(in crate::runtime) fn spawn_git_reconcile(
    token: CancellationToken,
    pool: Arc<DbPool>,
    config: AgentObservatoryConfig,
) -> Option<JoinHandle<()>> {
    (config.enabled && config.git.enabled).then(|| {
        tokio::spawn(async move {
            let roots = config
                .git
                .roots
                .iter()
                .map(|root| expand_root(root))
                .collect::<Vec<_>>();
            let discovery_options = DiscoveryOptions {
                max_depth: config.git.max_depth,
                max_repositories: config.git.max_repositories,
            };
            let options = ReconcileOptions {
                hostname: local_hostname(),
                command_timeout: Duration::from_millis(config.git.command_timeout_ms),
                max_commits_per_transition: config.git.max_commits_per_transition,
                store_changed_paths: config.git.store_changed_paths,
                store_author_name: config.git.store_author_name,
                store_author_email_hash: config.git.store_author_email_hash,
            };
            loop {
                if token.is_cancelled() {
                    break;
                }
                let discovery = {
                    let roots = roots.clone();
                    match tokio::task::spawn_blocking(move || {
                        discover_repositories(&roots, discovery_options)
                    })
                    .await
                    {
                        Ok(discovery) => discovery,
                        Err(error) => {
                            tracing::error!(error = %error,
                                "Agent Observatory Git discovery task failed");
                            tokio::select! {
                                biased;
                                () = token.cancelled() => break,
                                () = tokio::time::sleep(Duration::from_secs(
                                    config.git.reconcile_interval_secs,
                                )) => continue,
                            }
                        }
                    }
                };
                let mut healthy = discovery.warnings.is_empty();
                for warning in discovery.warnings {
                    tracing::warn!(path = %warning.path.display(), kind = ?warning.kind,
                        "Agent Observatory Git discovery warning");
                }
                let mut repositories = discovery.repositories;
                repositories.sort_by(|left, right| left.as_os_str().cmp(right.as_os_str()));
                let cursor_pool = Arc::clone(&pool);
                let cursor = match tokio::task::spawn_blocking(move || {
                    load_git_reconcile_cursor(&cursor_pool)
                })
                .await
                {
                    Ok(Ok((cursor, None))) => cursor,
                    Ok(Ok((cursor, Some(error)))) => {
                        healthy = false;
                        tracing::warn!(error = %error,
                            "Agent Observatory Git cursor was malformed and has been reset");
                        cursor
                    }
                    Ok(Err(error)) => {
                        healthy = false;
                        tracing::error!(error = %error, "Agent Observatory Git cursor load failed");
                        GitReconcileCursor::default()
                    }
                    Err(error) => {
                        healthy = false;
                        tracing::error!(error = %error, "Agent Observatory Git cursor load task failed");
                        GitReconcileCursor::default()
                    }
                };
                let selected = next_repository_index(&repositories, &cursor)
                    .and_then(|index| repositories.get(index).cloned());
                let mut reconciled = 0usize;
                if let Some(repository) = selected {
                    let observed_at =
                        chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                    match reconcile_one_repository(&pool, &repository, &options, &observed_at).await {
                        Ok(report) => {
                            reconciled += usize::from(report.topology.is_some());
                            healthy &= report.warnings.is_empty();
                            for warning in report.warnings {
                                tracing::warn!(path = %repository.display(), warning = ?warning,
                                    "Agent Observatory Git reconcile warning");
                            }
                            let checkpoint =
                                encode_git_reconcile_cursor(&repository.display().to_string());
                            let checkpoint_pool = Arc::clone(&pool);
                            let advance = tokio::task::spawn_blocking(move || {
                                projection_cursor(&checkpoint_pool, "git").and_then(|_| {
                                    advance_projection_cursor(&checkpoint_pool, "git", &checkpoint)
                                })
                            })
                            .await;
                            match advance {
                                Ok(Ok(())) => {}
                                Ok(Err(error)) => {
                                    healthy = false;
                                    tracing::error!(error = %error, "Agent Observatory Git progress cursor advance failed");
                                }
                                Err(error) => {
                                    healthy = false;
                                    tracing::error!(error = %error, "Agent Observatory Git progress cursor task failed");
                                }
                            }
                        }
                        Err(error) => {
                            healthy = false;
                            tracing::error!(path = %repository.display(), error = %error,
                                "Agent Observatory Git reconcile failed");
                        }
                    }
                }
                let status = if healthy { "ok" } else { "error" };
                record_health_blocking(&pool, "git", status, format!("reconciled={reconciled}"))
                    .await;
                tracing::debug!(reconciled, "Agent Observatory Git reconcile cycle completed");
                tokio::select! {
                    biased;
                    () = token.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_secs(config.git.reconcile_interval_secs)) => {}
                }
            }
        })
    })
}
