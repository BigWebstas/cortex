use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tower::util::ServiceExt;

use crate::api::{ApiState, router};
use crate::app::CortexService;
use crate::config::{
    AgentObservatoryConfig, ApiConfig, NotificationsConfig, Secret, StorageConfig,
};
use crate::db::{self, DbPool, LogBatchEntry, insert_logs_batch};
use crate::mcp::AuthPolicy;

fn ops_test_state(
    observatory_config: AgentObservatoryConfig,
) -> (ApiState, Arc<DbPool>, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("observatory-ops.db");
    let storage = StorageConfig {
        db_path,
        ..StorageConfig::default()
    };
    let pool = Arc::new(db::init_pool(&storage).unwrap());
    let service = CortexService::new(pool.clone(), storage);
    let api_config = ApiConfig {
        api_token: Secret(Some("read-secret".into())),
        admin_token: Secret(Some("admin-secret".into())),
        ..ApiConfig::default()
    };
    let state = ApiState::new(
        service,
        api_config,
        3100,
        true,
        Vec::new(),
        AuthPolicy::Mounted { auth_state: None },
        false,
        NotificationsConfig::default(),
        crate::stream::CursorKeys::resolved(Some("cursor-secret-0123456789abcdef"), &[], true)
            .unwrap(),
        json!({"contract_version": "1.0.0"}),
    )
    .unwrap()
    .with_agent_observatory((
        &observatory_config,
        crate::agent_observatory::stream::StreamHub::new(&observatory_config.stream),
    ));
    (state, pool, dir)
}

fn ops_router(state: ApiState) -> axum::Router {
    router(state)
        .unwrap()
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 55000))))
}

async fn send_json(
    app: &axum::Router,
    method: Method,
    uri: &str,
    bearer: Option<&str>,
    admin: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = bearer {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(token) = admin {
        builder = builder.header("x-cortex-admin-token", token);
    }
    let req_body = match body {
        Some(value) => {
            builder = builder.header(header::CONTENT_TYPE, "application/json");
            Body::from(value.to_string())
        }
        None => Body::empty(),
    };
    let response = app
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let parsed = serde_json::from_slice(&bytes).unwrap_or_else(|_| json!({}));
    (status, parsed)
}

async fn poll_backfill_until_status(app: &axum::Router, job_id: &str, expected: &[&str]) -> Value {
    for _ in 0..100 {
        let (status, body) = send_json(
            app,
            Method::GET,
            &format!("/api/agent-observatory/backfill/{job_id}"),
            Some("read-secret"),
            Some("admin-secret"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "poll failed: {body}");
        if let Some(current) = body.get("status").and_then(Value::as_str)
            && expected.contains(&current)
        {
            return body;
        }
        tokio::task::yield_now().await;
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("backfill job {job_id} did not reach {expected:?}");
}

fn seed_transcript_log(pool: &DbPool, timestamp: &str, session_id: &str, message: &str) {
    insert_logs_batch(
        pool,
        &[LogBatchEntry {
            timestamp: timestamp.into(),
            hostname: "devhost".into(),
            facility: Some("ai".into()),
            severity: "info".into(),
            app_name: Some("claude".into()),
            process_id: None,
            message: message.into(),
            raw: message.into(),
            source_ip: "127.0.0.1".into(),
            docker_checkpoint: None,
            ai_tool: Some("claude".into()),
            ai_project: Some("/workspace/cortex".into()),
            ai_session_id: Some(session_id.into()),
            ai_transcript_path: Some("/workspace/cortex/.claude/transcript.jsonl".into()),
            metadata_json: Some(json!({"role": "assistant"}).to_string()),
            http_status: None,
            auth_outcome: None,
            dns_blocked: None,
            event_action: None,
            parse_error: None,
        }],
    )
    .unwrap();
}

#[tokio::test]
async fn observatory_status_matches_openapi_schema_and_reports_lag_and_warnings() {
    let config = AgentObservatoryConfig {
        enabled: false,
        ..AgentObservatoryConfig::default()
    };
    let (state, pool, _dir) = ops_test_state(config);
    seed_transcript_log(
        &pool,
        "2026-11-27T12:00:00Z",
        "sess-status-1",
        "session activity",
    );
    crate::db::agent_observatory::record_projection_health(
        &pool,
        "projector",
        "degraded",
        "transient_fault",
    )
    .unwrap();

    let app = ops_router(state);

    let (unauth_status, _) = send_json(
        &app,
        Method::GET,
        "/api/agent-observatory/status",
        None,
        None,
        None,
    )
    .await;
    assert_eq!(unauth_status, StatusCode::UNAUTHORIZED);

    let (bad_query, _) = send_json(
        &app,
        Method::GET,
        "/api/agent-observatory/status?unknown=1",
        Some("read-secret"),
        None,
        None,
    )
    .await;
    assert_eq!(bad_query, StatusCode::BAD_REQUEST);

    let (status, body) = send_json(
        &app,
        Method::GET,
        "/api/agent-observatory/status",
        Some("read-secret"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let openapi: Value = serde_json::from_str(include_str!(
        "../../docs/contracts/agent-observatory.openapi.json"
    ))
    .unwrap();
    let expected_keys: BTreeSet<&str> = openapi["components"]["schemas"]["Status"]["properties"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let actual_keys: BTreeSet<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(actual_keys, expected_keys);

    assert_eq!(body["enabled"], false);
    assert_eq!(body["projection_version"], 1);
    assert!(body["schema_version"].as_i64().unwrap() >= 48);
    let logs_cursor = body["projector"]["cursors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["source_name"] == "logs")
        .unwrap();
    assert_eq!(logs_cursor["lag_rows"], 1);
    let warnings: Vec<&str> = body["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(warnings.contains(&"agent_observatory_disabled"));
    assert!(warnings.contains(&"projector_unhealthy"));
}

#[tokio::test]
async fn observatory_admin_routes_require_admin_token() {
    let (state, _pool, _dir) = ops_test_state(AgentObservatoryConfig::default());
    let app = ops_router(state);

    let cases = [
        (
            Method::POST,
            "/api/agent-observatory/reconcile",
            Some(json!({ "all": true, "dry_run": true })),
        ),
        (
            Method::POST,
            "/api/agent-observatory/backfill",
            Some(json!({ "source": "logs", "dry_run": true })),
        ),
        (Method::GET, "/api/agent-observatory/backfill/1", None),
        (Method::DELETE, "/api/agent-observatory/backfill/1", None),
        (
            Method::POST,
            "/api/agent-observatory/backfill/1/restart",
            None,
        ),
    ];

    for (method, path, body) in cases {
        let (status, resp) = send_json(&app, method, path, Some("read-secret"), None, body).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path} -> {resp}");
        assert_eq!(resp["error"], "admin_required", "{path} -> {resp}");
    }
}

#[tokio::test]
async fn observatory_reconcile_validates_target_and_enforces_single_flight() {
    let (state, _pool, _dir) = ops_test_state(AgentObservatoryConfig::default());
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    state
        .observatory_ops
        .set_reconcile_gate(Arc::clone(&entered), Arc::clone(&release));
    let app = ops_router(state);

    for invalid in [
        json!({}),
        json!({ "all": false }),
        json!({ "all": true, "repository_id": "1" }),
        json!({ "repository_id": "not-a-number" }),
        json!({ "all": true, "unexpected": 1 }),
    ] {
        let (status, resp) = send_json(
            &app,
            Method::POST,
            "/api/agent-observatory/reconcile",
            Some("read-secret"),
            Some("admin-secret"),
            Some(invalid.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid} -> {resp}");
        assert_eq!(resp["error"], "invalid_query");
    }

    let (missing_status, missing_resp) = send_json(
        &app,
        Method::POST,
        "/api/agent-observatory/reconcile",
        Some("read-secret"),
        Some("admin-secret"),
        Some(json!({ "repository_id": "999999" })),
    )
    .await;
    assert_eq!(missing_status, StatusCode::NOT_FOUND, "{missing_resp}");
    assert_eq!(missing_resp["error"], "repository_not_found");

    let (accepted_status, accepted) = send_json(
        &app,
        Method::POST,
        "/api/agent-observatory/reconcile",
        Some("read-secret"),
        Some("admin-secret"),
        Some(json!({ "all": true, "dry_run": true })),
    )
    .await;
    assert_eq!(accepted_status, StatusCode::ACCEPTED, "{accepted}");
    assert_eq!(accepted["status"], "accepted");
    assert!(accepted["job_id"].as_str().is_some());

    entered.notified().await;

    let (conflict_status, conflict) = send_json(
        &app,
        Method::POST,
        "/api/agent-observatory/reconcile",
        Some("read-secret"),
        Some("admin-secret"),
        Some(json!({ "all": true, "dry_run": true })),
    )
    .await;
    assert_eq!(conflict_status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(conflict["error"], "operation_in_progress");

    release.notify_waiters();
}

#[tokio::test]
async fn observatory_backfill_supports_validation_dry_run_cancel_and_restart() {
    let (state, pool, _dir) = ops_test_state(AgentObservatoryConfig::default());
    seed_transcript_log(
        &pool,
        "2026-11-27T12:10:00Z",
        "sess-backfill-1",
        "transcript backfill row",
    );

    let ops = state.observatory_ops.clone();
    let app = ops_router(state);

    // Invalid bounds and unknown fields fail closed with 400.
    for invalid in [
        json!({ "source": "logs", "from_id": "10", "until_id": "5" }),
        json!({ "source": "not_a_source" }),
        json!({ "source": "logs", "extra": true }),
    ] {
        let (status, resp) = send_json(
            &app,
            Method::POST,
            "/api/agent-observatory/backfill",
            Some("read-secret"),
            Some("admin-secret"),
            Some(invalid.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{invalid} -> {resp}");
    }

    // Dry-run completes without writing agent_runs and matches OpenAPI BackfillJob keys.
    let (dry_status, dry_accepted) = send_json(
        &app,
        Method::POST,
        "/api/agent-observatory/backfill",
        Some("read-secret"),
        Some("admin-secret"),
        Some(json!({ "source": "logs", "dry_run": true })),
    )
    .await;
    assert_eq!(dry_status, StatusCode::ACCEPTED, "{dry_accepted}");
    let dry_id = dry_accepted["job_id"].as_str().unwrap().to_string();
    let dry_done = poll_backfill_until_status(&app, &dry_id, &["completed"]).await;

    let openapi: Value = serde_json::from_str(include_str!(
        "../../docs/contracts/agent-observatory.openapi.json"
    ))
    .unwrap();
    let expected_keys: BTreeSet<&str> =
        openapi["components"]["schemas"]["BackfillJob"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
    let actual_keys: BTreeSet<&str> = dry_done
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(actual_keys, expected_keys);
    assert_eq!(dry_done["processed"], 1);
    assert_eq!(dry_done["total"], 1);
    let runs_after_dry: i64 = pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM agent_runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs_after_dry, 0, "dry_run must not mutate agent_runs");

    // Restarting a completed job returns 409 Conflict.
    let (restart_completed_status, _) = send_json(
        &app,
        Method::POST,
        &format!("/api/agent-observatory/backfill/{dry_id}/restart"),
        Some("read-secret"),
        Some("admin-secret"),
        None,
    )
    .await;
    assert_eq!(restart_completed_status, StatusCode::CONFLICT);

    // Gate a real backfill so we can deterministically verify 409 conflict + cooperative cancel + restart.
    let entered = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    ops.set_backfill_gate(Arc::clone(&entered), Arc::clone(&release));

    let (start_status, started) = send_json(
        &app,
        Method::POST,
        "/api/agent-observatory/backfill",
        Some("read-secret"),
        Some("admin-secret"),
        Some(json!({ "source": "logs", "from_id": "1", "until_id": "100", "dry_run": false })),
    )
    .await;
    assert_eq!(start_status, StatusCode::ACCEPTED, "{started}");
    let job_id = started["job_id"].as_str().unwrap().to_string();
    entered.notified().await;

    // Second concurrent backfill must fail with 409 operation_in_progress.
    let (dup_status, dup_body) = send_json(
        &app,
        Method::POST,
        "/api/agent-observatory/backfill",
        Some("read-secret"),
        Some("admin-secret"),
        Some(json!({ "source": "logs" })),
    )
    .await;
    assert_eq!(dup_status, StatusCode::CONFLICT, "{dup_body}");
    assert_eq!(dup_body["error"], "operation_in_progress");

    // Cooperative DELETE returns 202 with observable cancel_requested status.
    let (cancel_status, cancel_body) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/agent-observatory/backfill/{job_id}"),
        Some("read-secret"),
        Some("admin-secret"),
        None,
    )
    .await;
    assert_eq!(cancel_status, StatusCode::ACCEPTED, "{cancel_body}");
    assert_eq!(cancel_body["status"], "cancel_requested");

    release.notify_waiters();
    let cancelled = poll_backfill_until_status(&app, &job_id, &["cancelled"]).await;
    assert!(cancelled["finished_at"].as_str().is_some());

    // Cancelling an already-cancelled job returns 409.
    let (re_cancel_status, _) = send_json(
        &app,
        Method::DELETE,
        &format!("/api/agent-observatory/backfill/{job_id}"),
        Some("read-secret"),
        Some("admin-secret"),
        None,
    )
    .await;
    assert_eq!(re_cancel_status, StatusCode::CONFLICT);

    // Restarting the cancelled job creates a new job with restart_of_job_id lineage and projects the row.
    let (restart_status, restarted) = send_json(
        &app,
        Method::POST,
        &format!("/api/agent-observatory/backfill/{job_id}/restart"),
        Some("read-secret"),
        Some("admin-secret"),
        None,
    )
    .await;
    assert_eq!(restart_status, StatusCode::ACCEPTED, "{restarted}");
    let restarted_id = restarted["job_id"].as_str().unwrap().to_string();
    assert_ne!(restarted_id, job_id);

    let completed = poll_backfill_until_status(&app, &restarted_id, &["completed"]).await;
    assert_eq!(completed["restart_of_job_id"], job_id);
    assert_eq!(completed["from_id"], "1");
    assert_eq!(completed["until_id"], "100");
    assert_eq!(completed["processed"], 1);
    let runs_after_real: i64 = pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM agent_runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs_after_real, 1);

    // Unknown job returns 404.
    let (missing_status, _) = send_json(
        &app,
        Method::GET,
        "/api/agent-observatory/backfill/999999",
        Some("read-secret"),
        Some("admin-secret"),
        None,
    )
    .await;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
}
