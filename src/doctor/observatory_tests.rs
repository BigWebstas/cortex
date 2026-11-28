use std::sync::Arc;

use rusqlite::params;

use super::evaluate_observatory_doctor;
use crate::agent_observatory::stream::StreamHub;
use crate::agent_observatory::{
    AGENT_OBSERVATORY_PROJECTION_VERSION, AGENT_OBSERVATORY_SCHEMA_VERSION,
};
use crate::app::CortexService;
use crate::app::agent_observatory_ops::{
    GitObserverStatusSection, ObservatoryStatusResponse, ProjectorStatusSection,
    StreamStatusSection, WebBundleStatus,
};
use crate::config::{AgentObservatoryConfig, StorageConfig};
use crate::db::agent_observatory_status::{
    OtlpSignalSnapshot, ProjectionCursorSnapshot, WorkerHealthSnapshot,
};
use crate::db::{self, LogBatchEntry, init_pool, insert_logs_batch};
use crate::setup::SetupStatus;

fn healthy_status() -> ObservatoryStatusResponse {
    ObservatoryStatusResponse {
        enabled: true,
        schema_version: AGENT_OBSERVATORY_SCHEMA_VERSION,
        projection_version: AGENT_OBSERVATORY_PROJECTION_VERSION,
        projector: ProjectorStatusSection {
            running: true,
            poll_ms: 500,
            page_rows: 500,
            page_bytes: 4_194_304,
            health: Some(WorkerHealthSnapshot {
                worker: "projector".into(),
                status: "ok".into(),
                detail: "projected=10".into(),
                attempts: 0,
                updated_at: Some("2026-11-28T10:00:00.000Z".into()),
            }),
            cursors: vec![ProjectionCursorSnapshot {
                source_name: "logs".into(),
                last_source_id: "10".into(),
                source_max_id: "10".into(),
                lag_rows: 0,
                updated_at: Some("2026-11-28T10:00:00.000Z".into()),
            }],
            storage_estimate: None,
            mismatched_projection_runs: 0,
        },
        git_observer: GitObserverStatusSection {
            enabled: true,
            roots_configured: 1,
            max_repositories: 120,
            reconcile_interval_secs: 60,
            repositories: 2,
            active_worktrees: 3,
            removed_worktrees: 0,
            health: Some(WorkerHealthSnapshot {
                worker: "git".into(),
                status: "ok".into(),
                detail: "reconciled=1".into(),
                attempts: 0,
                updated_at: Some("2026-11-28T10:00:00.000Z".into()),
            }),
        },
        stream: StreamStatusSection {
            active_clients: 1,
            max_clients: 256,
            client_queue: 256,
            replay_limit: 1_000,
            outbox_retention_secs: 86_400,
            max_event_bytes: 65_536,
            outbox_oldest_id: Some("1".into()),
            outbox_latest_id: Some("5".into()),
            outbox_count: 5,
        },
        otlp: OtlpSignalSnapshot {
            spans_count: 12,
            latest_span_received_at: Some("2026-11-28T10:00:00.000Z".into()),
            metric_points_count: 34,
            latest_metric_received_at: Some("2026-11-28T10:00:00.000Z".into()),
        },
        web: WebBundleStatus {
            embedded: true,
            source_revision: Some("abc1234".into()),
            aurora_revision: Some("19e87c0000000000000000000000000000000000".into()),
            next_version: Some("16.2.11".into()),
            asset_count: 42,
        },
        warnings: Vec::new(),
    }
}

#[test]
fn healthy_fixture_with_new_transcript_forward_env_is_clean() {
    let dir = tempfile::tempdir().unwrap();
    let env_path = dir.path().join(".env");
    let raw = "CORTEX_AGENT_AI_TRANSCRIPT_FORWARD=true\n";
    std::fs::write(&env_path, raw).unwrap();

    let report = evaluate_observatory_doctor(&healthy_status(), Some(&env_path), false);
    assert_eq!(report.warning_count, 0, "{:?}", report.checks);
    assert_eq!(report.error_count, 0, "{:?}", report.checks);
    assert!(report.checks.iter().any(|c| {
        c.code == "otlp_signals"
            && c.detail.contains("/v1/traces")
            && c.detail.contains("/v1/metrics")
    }));
    assert!(
        report
            .checks
            .iter()
            .any(|c| { c.code == "stream_bounds" && c.detail.contains("clients=1/256") })
    );
    assert!(
        report
            .checks
            .iter()
            .any(|c| { c.code == "web_bundle" && c.detail.contains("aurora=19e87c") })
    );
    // Strictly read-only.
    assert_eq!(std::fs::read_to_string(&env_path).unwrap(), raw);
}

#[test]
fn each_injected_condition_produces_one_named_warning_or_error_with_remediation() {
    // 1. Disabled
    let mut disabled = healthy_status();
    disabled.enabled = false;
    let r = evaluate_observatory_doctor(&disabled, None, false);
    assert!(
        r.checks
            .iter()
            .any(|c| c.code == "agent_observatory_disabled"
                && matches!(c.status, SetupStatus::Warn)
                && c.remediation.is_some())
    );

    // 2. Projector stopped
    let mut stopped = healthy_status();
    stopped.projector.health = None;
    let r = evaluate_observatory_doctor(&stopped, None, false);
    assert!(r.checks.iter().any(|c| c.code == "projector_stopped"
        && matches!(c.status, SetupStatus::Warn)
        && c.remediation.is_some()));

    // 3. Projector unhealthy
    let mut unhealthy = healthy_status();
    unhealthy.projector.health.as_mut().unwrap().status = "error".into();
    let r = evaluate_observatory_doctor(&unhealthy, None, false);
    assert!(r.checks.iter().any(|c| c.code == "projector_unhealthy"
        && matches!(c.status, SetupStatus::Error)
        && c.remediation.is_some()));

    // 4. Projector lagged
    let mut lagged = healthy_status();
    lagged.projector.cursors[0].lag_rows = 42;
    let r = evaluate_observatory_doctor(&lagged, None, false);
    assert!(r.checks.iter().any(|c| c.code == "projector_lagged"
        && matches!(c.status, SetupStatus::Warn)
        && c.detail.contains("logs=42")
        && c.remediation.is_some()));

    // 5. Git observer overflow
    let mut overflow = healthy_status();
    overflow.git_observer.health.as_mut().unwrap().detail = "watcher_overflow=1".into();
    let r = evaluate_observatory_doctor(&overflow, None, false);
    assert!(r.checks.iter().any(|c| c.code == "git_observer_overflow"
        && matches!(c.status, SetupStatus::Warn)
        && c.remediation.is_some()));

    // 6. Stale web manifest
    let r = evaluate_observatory_doctor(&healthy_status(), None, true);
    assert!(r.checks.iter().any(|c| c.code == "web_manifest_stale"
        && matches!(c.status, SetupStatus::Warn)
        && c.remediation.is_some()));

    // 7. Missing embedded web bundle
    let mut no_web = healthy_status();
    no_web.web.embedded = false;
    let r = evaluate_observatory_doctor(&no_web, None, false);
    assert!(r.checks.iter().any(|c| c.code == "web_bundle_not_embedded"
        && matches!(c.status, SetupStatus::Warn)
        && c.remediation.is_some()));

    // 8. Schema behind target
    let mut old_schema = healthy_status();
    old_schema.schema_version = AGENT_OBSERVATORY_SCHEMA_VERSION - 1;
    let r = evaluate_observatory_doctor(&old_schema, None, false);
    assert!(
        r.checks
            .iter()
            .any(|c| c.code == "schema_version_behind_target"
                && matches!(c.status, SetupStatus::Error)
                && c.remediation.is_some())
    );

    // 9. Projection version mismatch
    let mut bad_proj = healthy_status();
    bad_proj.projector.mismatched_projection_runs = 3;
    let r = evaluate_observatory_doctor(&bad_proj, None, false);
    assert!(
        r.checks
            .iter()
            .any(|c| c.code == "projection_version_mismatch"
                && matches!(c.status, SetupStatus::Error)
                && c.remediation.is_some())
    );

    // 10. Detail storage blocked
    let mut blocked = healthy_status();
    blocked.projector.health.as_mut().unwrap().detail =
        "storage_budget_blocked=true,blocked_cycles=2".into();
    let r = evaluate_observatory_doctor(&blocked, None, false);
    assert!(
        r.checks
            .iter()
            .any(|c| c.code == "observatory_detail_storage_blocked"
                && matches!(c.status, SetupStatus::Warn)
                && c.remediation.is_some())
    );

    // 11. Stream capacity saturated
    let mut saturated = healthy_status();
    saturated.stream.active_clients = saturated.stream.max_clients;
    let r = evaluate_observatory_doctor(&saturated, None, false);
    assert!(
        r.checks
            .iter()
            .any(|c| c.code == "stream_clients_at_capacity"
                && matches!(c.status, SetupStatus::Warn)
                && c.remediation.is_some())
    );

    // 12. Legacy-only transcript forwarding env (read-only, clarifies remote forwarding only)
    let dir = tempfile::tempdir().unwrap();
    let legacy_env = dir.path().join("legacy.env");
    let legacy_raw = "CORTEX_AGENT_AI_TRANSCRIPTS=true\n";
    std::fs::write(&legacy_env, legacy_raw).unwrap();
    let r = evaluate_observatory_doctor(&healthy_status(), Some(&legacy_env), false);
    let legacy_check = r
        .checks
        .iter()
        .find(|c| c.code == "legacy_transcript_forward_env")
        .expect("legacy check");
    assert!(matches!(legacy_check.status, SetupStatus::Warn));
    assert!(legacy_check.detail.contains("remote transcript forwarding"));
    assert!(
        legacy_check
            .detail
            .contains("local session ingestion is unaffected")
    );
    assert_eq!(std::fs::read_to_string(&legacy_env).unwrap(), legacy_raw);

    // 13. Conflicting transcript forwarding env (read-only, clarifies remote forwarding only)
    let conflict_env = dir.path().join("conflict.env");
    let conflict_raw =
        "CORTEX_AGENT_AI_TRANSCRIPTS=true\nCORTEX_AGENT_AI_TRANSCRIPT_FORWARD=false\n";
    std::fs::write(&conflict_env, conflict_raw).unwrap();
    let r = evaluate_observatory_doctor(&healthy_status(), Some(&conflict_env), false);
    let conflict_check = r
        .checks
        .iter()
        .find(|c| c.code == "conflicting_transcript_forward_env")
        .expect("conflict check");
    assert!(matches!(conflict_check.status, SetupStatus::Error));
    assert!(
        conflict_check
            .detail
            .contains("remote transcript forwarding")
    );
    assert!(
        conflict_check
            .detail
            .contains("local session ingestion is unaffected")
    );
    assert_eq!(
        std::fs::read_to_string(&conflict_env).unwrap(),
        conflict_raw
    );
}

#[tokio::test]
async fn live_observatory_status_emits_lag_stopped_overflow_and_projection_mismatch_warnings() {
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageConfig::for_test(dir.path().join("doctor-status.db"));
    let pool = Arc::new(init_pool(&storage).unwrap());

    // Insert a log row so logs cursor lags, a run with mismatched projection_version,
    // and a git health row reporting overflow.
    insert_logs_batch(
        &pool,
        &[LogBatchEntry {
            timestamp: "2026-11-28T10:00:00.000Z".into(),
            hostname: "devhost".into(),
            facility: Some("ai".into()),
            severity: "info".into(),
            app_name: Some("claude".into()),
            process_id: None,
            message: "lag row".into(),
            raw: "lag row".into(),
            source_ip: "127.0.0.1".into(),
            docker_checkpoint: None,
            ai_tool: Some("claude".into()),
            ai_project: None,
            ai_session_id: Some("sess-lag".into()),
            ai_transcript_path: None,
            metadata_json: None,
            http_status: None,
            auth_outcome: None,
            dns_blocked: None,
            event_action: None,
            parse_error: None,
        }],
    )
    .unwrap();
    {
        let conn = pool.get().unwrap();
        let now = "2026-11-28T10:00:00.000Z";
        conn.execute(
            "INSERT INTO agent_runs
             (run_key, native_session_id, tool, hostname, status, status_reason, status_observed_at, started_at, last_activity_at, event_count, projection_version, freshness_json, metadata_json, created_at, updated_at)
             VALUES ('run-old-proj', 'sess-old', 'claude', 'devhost', 'completed', 'done', ?1, ?1, ?1, 0, 99, '{}', '{}', ?1, ?1)",
            params![now],
        )
        .unwrap();
    }
    db::agent_observatory::record_projection_health(&pool, "git", "ok", "watcher_overflow=1")
        .unwrap();

    let service = CortexService::new(Arc::clone(&pool), storage);
    let config = AgentObservatoryConfig {
        enabled: true,
        ..AgentObservatoryConfig::default()
    };
    let status = service
        .observatory_status(&config, StreamHub::new(&config.stream).status())
        .await
        .unwrap();
    assert_eq!(status.projector.mismatched_projection_runs, 1);
    assert!(
        status
            .warnings
            .contains(&"projection_version_mismatch".to_string())
    );
    assert!(status.warnings.contains(&"projector_stopped".to_string()));
    assert!(status.warnings.contains(&"projector_lagged".to_string()));
    assert!(
        status
            .warnings
            .contains(&"git_observer_overflow".to_string())
    );
}
