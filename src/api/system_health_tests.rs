use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::to_bytes;
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Request, StatusCode, header};
use tower::util::ServiceExt;

use crate::api::{ApiState, router};
use crate::app::CortexService;
use crate::config::{ApiConfig, DockerHostConfig, DockerIngestConfig, StorageConfig};
use crate::db::{self, LogBatchEntry, insert_logs_batch};
use crate::mcp::AuthPolicy;
use crate::observability::RuntimeObservability;

fn build_test_app() -> (
    axum::Router,
    Arc<db::DbPool>,
    Arc<RuntimeObservability>,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = StorageConfig::default();
    storage.db_path = dir.path().join("system-health-test.db");
    storage.max_db_size_mb = 512;
    storage.min_free_disk_mb = 128;
    let pool = Arc::new(db::init_pool(&storage).unwrap());
    let obs = Arc::new(RuntimeObservability::default());
    let docker_cfg = DockerIngestConfig {
        enabled: true,
        hosts: vec![
            DockerHostConfig {
                name: "zeus".into(),
                base_url: "http://user:secret@10.0.0.10:2375".into(),
                excluded_containers: vec![],
                allow_insecure_http: true,
            },
            DockerHostConfig {
                name: "archie".into(),
                base_url: "http://10.0.0.11:2375".into(),
                excluded_containers: vec![],
                allow_insecure_http: true,
            },
        ],
        ..Default::default()
    };
    obs.system_health
        .seed_docker_hosts(&docker_cfg.hosts, docker_cfg.enabled);
    obs.system_health
        .record_docker_host_connected("zeus", "http://user:secret@10.0.0.10:2375", 12);
    obs.system_health.record_docker_host_failed(
        "archie",
        "http://10.0.0.11:2375",
        "connection refused",
    );
    obs.system_health
        .record_wal_checkpoint("passive", 0, 420, 420);
    obs.record_writer_retained(5, true);

    let service = CortexService::new(Arc::clone(&pool), storage)
        .with_observability(Arc::clone(&obs))
        .with_docker_ingest_config(docker_cfg);
    let api_cfg = ApiConfig {
        api_token: crate::config::Secret(Some("read-secret".into())),
        admin_token: crate::config::Secret(Some("admin-secret".into())),
        ..Default::default()
    };
    let state = ApiState::new(
        service,
        api_cfg,
        3100,
        true,
        vec![],
        AuthPolicy::Mounted { auth_state: None },
        false,
        Default::default(),
        crate::stream::CursorKeys::resolved(None, &[], true).unwrap(),
        serde_json::json!({}),
    )
    .unwrap();
    let app = router(state)
        .unwrap()
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40000))));
    (app, pool, obs, dir)
}

#[tokio::test]
async fn system_health_reports_db_wal_disks_gaps_coverage_and_docker_hosts() {
    let (app, pool, _obs, _dir) = build_test_app();
    let now = chrono::Utc::now().to_rfc3339();

    // Seed a heartbeat + disk for archie and a log-only host (atlas) with unknown agent/disk/spool.
    {
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO host_heartbeats (
                 id, host_id, hostname, source_ip, sampled_at, received_at, boot_id,
                 uptime_secs, sequence, collection_ms, partial, agent_version, os, architecture, metadata_json
             ) VALUES (1, 'hb-archie', 'archie', '10.0.0.11', ?1, ?1, 'boot-1', 1000, 1, 12, 0, '3.18.1', 'linux', 'x86_64',
                       '{\"agent\":{\"retry_backlog\":3}}')",
            [&now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO host_heartbeats_latest (
                 host_id, heartbeat_id, hostname, sampled_at, received_at, partial,
                 agent_version, os, architecture, metadata_json
             ) VALUES ('hb-archie', 1, 'archie', ?1, ?1, 0, '3.18.1', 'linux', 'x86_64',
                       '{\"agent\":{\"retry_backlog\":3}}')",
            [&now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO heartbeat_disks (
                 heartbeat_id, mountpoint, filesystem, total_bytes, available_bytes, used_percent
             ) VALUES (1, '/', 'ext4', 100000000000, 500000000, 99.5)",
            [],
        )
        .unwrap();
    }

    // Seed an explicit forwarding gap + an AI transcript event for archie + a log-only host.
    insert_logs_batch(
        &pool,
        &[
            LogBatchEntry {
                timestamp: now.clone(),
                hostname: "archie".into(),
                facility: Some("local0".into()),
                severity: "warning".into(),
                app_name: Some("cortex-agent-forward".into()),
                process_id: None,
                message: "syslog forwarding retention gap: sequence 10 through 25 (spool_full)".into(),
                raw: String::new(),
                source_ip: "agent-syslog://10.0.0.11".into(),
                docker_checkpoint: None,
                ai_tool: None,
                ai_project: None,
                ai_session_id: None,
                ai_transcript_path: None,
                metadata_json: Some(
                    r#"{"source_kind":"syslog-forward-gap","reason_code":"spool_full","from_sequence":10,"to_sequence":25}"#
                        .into(),
                ),
                http_status: None,
                auth_outcome: None,
                dns_blocked: None,
                event_action: None,
                parse_error: None,
            },
            LogBatchEntry {
                timestamp: now.clone(),
                hostname: "archie".into(),
                facility: None,
                severity: "info".into(),
                app_name: Some("claude".into()),
                process_id: None,
                message: "session step".into(),
                raw: String::new(),
                source_ip: "transcript://archie".into(),
                docker_checkpoint: None,
                ai_tool: Some("claude".into()),
                ai_project: Some("cortex".into()),
                ai_session_id: Some("sess-1".into()),
                ai_transcript_path: Some("/tmp/s1.jsonl".into()),
                metadata_json: None,
                http_status: None,
                auth_outcome: None,
                dns_blocked: None,
                event_action: None,
                parse_error: None,
            },
            LogBatchEntry {
                timestamp: now.clone(),
                hostname: "atlas".into(),
                facility: None,
                severity: "info".into(),
                app_name: Some("sshd".into()),
                process_id: None,
                message: "accepted key".into(),
                raw: String::new(),
                source_ip: "10.0.0.20".into(),
                docker_checkpoint: None,
                ai_tool: None,
                ai_project: None,
                ai_session_id: None,
                ai_transcript_path: None,
                metadata_json: None,
                http_status: None,
                auth_outcome: None,
                dns_blocked: None,
                event_action: None,
                parse_error: None,
            },
        ],
    )
    .unwrap();

    // Unauthenticated rejected.
    let unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/system-health")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let resp = app
        .oneshot(
            Request::builder()
                .uri("/api/system-health")
                .header(header::AUTHORIZATION, "Bearer read-secret")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body = to_bytes(resp.into_body(), 1024 * 256).await.unwrap();
    let json: serde_json::Value = serde_json::from_slice(&body).unwrap();

    // DB & WAL & write blocks
    assert_eq!(json["database"]["max_db_size_mb"], 512);
    assert_eq!(json["database"]["wal_checkpoint"]["last_log_frames"], 420);
    assert_eq!(json["database"]["write_blocks"]["transitions"], 1);
    assert_eq!(json["database"]["write_blocks"]["blocked_events"], 1);

    // Fleet: archie has disk + spool_depth=3; atlas has null spool_depth (unknown, never 0)
    let fleet = json["fleet"].as_array().unwrap();
    let archie = fleet.iter().find(|h| h["hostname"] == "archie").unwrap();
    assert_eq!(archie["agent_version"], "3.18.1");
    assert_eq!(archie["spool_depth"], 3);
    assert_eq!(archie["lowest_free_disk_bytes"], 500_000_000);
    let atlas = fleet.iter().find(|h| h["hostname"] == "atlas").unwrap();
    assert!(atlas["spool_depth"].is_null());
    assert!(atlas["agent_version"].is_null());
    assert_eq!(atlas["status"], "unknown");

    // Explicit gap surfaced
    let gaps = json["gaps_and_losses"]["explicit_gaps"].as_array().unwrap();
    assert_eq!(gaps.len(), 1);
    assert_eq!(gaps[0]["reason_code"], "spool_full");
    assert_eq!(gaps[0]["dropped_count"], 16);

    // Source coverage matrix: archie has claude=observed, codex=unknown (not 0)
    let rows = json["source_coverage"]["rows"].as_array().unwrap();
    let archie_cov = rows.iter().find(|r| r["hostname"] == "archie").unwrap();
    let cells = archie_cov["cells"].as_array().unwrap();
    let claude = cells.iter().find(|c| c["provider"] == "claude").unwrap();
    let codex = cells.iter().find(|c| c["provider"] == "codex").unwrap();
    assert_eq!(claude["coverage"], "observed");
    assert_eq!(codex["coverage"], "unknown");
    assert!(codex["observed_events"].is_null());

    // Docker hosts: credentials redacted, statuses accurate
    let docker_hosts = json["docker_hosts"]["hosts"].as_array().unwrap();
    let zeus = docker_hosts.iter().find(|h| h["name"] == "zeus").unwrap();
    assert_eq!(zeus["status"], "connected");
    assert_eq!(zeus["endpoint"], "http://10.0.0.10:2375");
    assert_eq!(zeus["container_count"], 12);
    let archie_docker = docker_hosts.iter().find(|h| h["name"] == "archie").unwrap();
    assert_eq!(archie_docker["status"], "unreachable");
    assert_eq!(archie_docker["last_error"], "connection refused");
}

#[tokio::test]
async fn ack_error_pattern_snoozes_and_saved_investigations_roundtrip() {
    let (app, pool, _obs, _dir) = build_test_app();
    let now = chrono::Utc::now().to_rfc3339();
    {
        let conn = pool.get().unwrap();
        conn.execute(
            "INSERT INTO error_signatures (
                 signature_hash, normalizer_version, template, sample_message,
                 sample_hostname, sample_app_name, severity, first_seen_at, last_seen_at, total_count
             ) VALUES ('h1', 1, 'connection reset by peer <n>', 'connection reset by peer 42', 'zeus', 'nginx', 'err', ?1, ?1, 7)",
            [&now],
        )
        .unwrap();
    }

    // Snooze by pattern requires admin token.
    let snooze = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/errors/ack-pattern")
                .header(header::AUTHORIZATION, "Bearer read-secret")
                .header("X-Cortex-Admin-Token", "admin-secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(
                    r#"{"pattern":"connection reset","snooze_minutes":60}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(snooze.status(), StatusCode::OK);
    let snooze_body: serde_json::Value =
        serde_json::from_slice(&to_bytes(snooze.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(snooze_body["matched_count"], 1);
    assert!(snooze_body["snoozed_until"].is_string());

    // Unaddressed list hides the snoozed signature by default.
    let list_hidden = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/errors/unaddressed")
                .header(header::AUTHORIZATION, "Bearer read-secret")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let hidden_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(list_hidden.into_body(), 65536).await.unwrap()).unwrap();
    assert_eq!(hidden_json["signatures"].as_array().unwrap().len(), 0);

    // Saved investigations roundtrip: create, list, get, delete.
    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/investigations/saved")
                .header(header::AUTHORIZATION, "Bearer read-secret")
                .header(header::CONTENT_TYPE, "application/json")
                .body(axum::body::Body::from(
                    r#"{"title":"Archie disk incident","prompt":"Why did archie fill up?","host":"archie","since":"2026-12-04T00:00:00Z","until":"2026-12-04T06:00:00Z"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_json: serde_json::Value =
        serde_json::from_slice(&to_bytes(created.into_body(), 65536).await.unwrap()).unwrap();
    let id = created_json["id"].as_str().unwrap().to_string();

    let fetched = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/investigations/saved/{id}"))
                .header(header::AUTHORIZATION, "Bearer read-secret")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fetched.status(), StatusCode::OK);

    let deleted = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/v1/investigations/saved/{id}"))
                .header(header::AUTHORIZATION, "Bearer read-secret")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(deleted.status(), StatusCode::NO_CONTENT);
}

#[test]
fn system_health_queries_use_indexes_instead_of_full_table_scans() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::init_pool(&StorageConfig::for_test(dir.path().join("plan.db"))).unwrap();
    let conn = pool.get().unwrap();

    let gap_plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT hostname, timestamp, received_at, message, metadata_json
             FROM logs
             WHERE app_name = 'cortex-agent-forward'
               AND json_extract(metadata_json, '$.source_kind') = 'syslog-forward-gap'
             ORDER BY received_at DESC, id DESC
             LIMIT 50",
        )
        .unwrap()
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        gap_plan
            .iter()
            .any(|detail| detail.contains("USING INDEX idx_logs_app_name")),
        "explicit gaps query must use app_name index, got: {gap_plan:?}"
    );
    assert!(
        !gap_plan
            .iter()
            .any(|detail| detail.starts_with("SCAN logs")),
        "explicit gaps query must not full-scan logs: {gap_plan:?}"
    );

    let otlp_plan: Vec<String> = conn
        .prepare(
            "EXPLAIN QUERY PLAN
             SELECT hostname, COUNT(*), MAX(received_at)
             FROM otel_metric_points
             WHERE metric_name >= 'claude_code.' AND metric_name < 'claude_code/'
               AND hostname != ''
             GROUP BY hostname",
        )
        .unwrap()
        .query_map([], |row| row.get(3))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert!(
        otlp_plan
            .iter()
            .any(|detail| detail.contains("USING INDEX idx_otel_metric_points_name_time")),
        "OTLP coverage query must use metric_name index, got: {otlp_plan:?}"
    );
}

#[test]
fn source_coverage_matrix_merges_ai_session_rollup_and_delta_logs() {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::init_pool(&StorageConfig::for_test(dir.path().join("rollup.db"))).unwrap();
    let now = chrono::Utc::now().to_rfc3339();

    // Seed an initial AI log and materialize `ai_session_rollup`.
    insert_logs_batch(
        &pool,
        &[LogBatchEntry {
            timestamp: now.clone(),
            hostname: "zeus".into(),
            facility: None,
            severity: "info".into(),
            app_name: Some("claude".into()),
            process_id: None,
            message: "pre-rollup event".into(),
            raw: String::new(),
            source_ip: "transcript://zeus".into(),
            docker_checkpoint: None,
            ai_tool: Some("claude".into()),
            ai_project: Some("cortex".into()),
            ai_session_id: Some("sess-a".into()),
            ai_transcript_path: Some("/tmp/a.jsonl".into()),
            metadata_json: None,
            http_status: None,
            auth_outcome: None,
            dns_blocked: None,
            event_action: None,
            parse_error: None,
        }],
    )
    .unwrap();
    db::refresh_ai_session_rollup_if_stale(&pool).unwrap();

    // Insert a post-watermark delta log (codex) that is not yet in `ai_session_rollup`.
    insert_logs_batch(
        &pool,
        &[LogBatchEntry {
            timestamp: now.clone(),
            hostname: "zeus".into(),
            facility: None,
            severity: "info".into(),
            app_name: Some("codex".into()),
            process_id: None,
            message: "post-rollup delta event".into(),
            raw: String::new(),
            source_ip: "transcript://zeus".into(),
            docker_checkpoint: None,
            ai_tool: Some("codex".into()),
            ai_project: Some("cortex".into()),
            ai_session_id: Some("sess-b".into()),
            ai_transcript_path: Some("/tmp/b.jsonl".into()),
            metadata_json: None,
            http_status: None,
            auth_outcome: None,
            dns_blocked: None,
            event_action: None,
            parse_error: None,
        }],
    )
    .unwrap();

    let matrix = db::query_source_coverage_matrix(&pool).unwrap();
    let zeus = matrix
        .rows
        .iter()
        .find(|row| row.hostname == "zeus")
        .expect("zeus host present");
    let claude = zeus
        .cells
        .iter()
        .find(|c| c.provider == "claude")
        .expect("claude cell");
    let codex = zeus
        .cells
        .iter()
        .find(|c| c.provider == "codex")
        .expect("codex cell");
    assert_eq!(claude.coverage, "observed");
    assert_eq!(claude.observed_events, Some(1));
    assert_eq!(codex.coverage, "observed");
    assert_eq!(codex.observed_events, Some(1));
}
