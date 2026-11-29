use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use axum::body::{Body, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use opentelemetry_proto::tonic::collector::logs::v1::ExportLogsServiceRequest;
use opentelemetry_proto::tonic::collector::metrics::v1::ExportMetricsServiceRequest;
use opentelemetry_proto::tonic::collector::trace::v1::{
    ExportTraceServiceRequest, ExportTraceServiceResponse,
};
use opentelemetry_proto::tonic::common::v1::{AnyValue, KeyValue, any_value::Value as OtlpVal};
use opentelemetry_proto::tonic::logs::v1::{LogRecord, ResourceLogs, ScopeLogs};
use opentelemetry_proto::tonic::metrics::v1::{
    Metric, NumberDataPoint, ResourceMetrics, ScopeMetrics, Sum, metric, number_data_point,
};
use opentelemetry_proto::tonic::resource::v1::Resource;
use opentelemetry_proto::tonic::trace::v1::{ResourceSpans, ScopeSpans, Span};
use parking_lot::Mutex;
use prost::Message;
use rusqlite::params;
use tower::util::ServiceExt;

use super::{
    estimate_observatory_storage, evaluate_storage_budget_state, observatory_detail_budget_bytes,
};
use crate::agent_observatory::stream::StreamHub;
use crate::app::CortexService;
use crate::config::{AgentObservatoryConfig, AgentObservatoryPrivacyConfig, StorageConfig};
use crate::db::agent_observatory::{projection_cursor, record_projection_health};
use crate::db::{DbPool, LogBatchEntry, enforce_storage_budget, init_pool, insert_logs_batch};
use crate::mcp::AuthPolicy;
use crate::otlp::{OtlpCounters, OtlpState, router as otlp_router};
use crate::runtime::agent_observatory::run_projection_cycle_with_budget;

fn test_db(name: &str) -> (tempfile::TempDir, StorageConfig, Arc<DbPool>) {
    let dir = tempfile::tempdir().unwrap();
    let mut storage = StorageConfig::for_test(dir.path().join(name));
    storage.max_db_size_mb = 64;
    storage.recovery_db_size_mb = 48;
    let pool = Arc::new(init_pool(&storage).unwrap());
    (dir, storage, pool)
}

fn seed_all_observatory_table_groups(pool: &DbPool) {
    let conn = pool.get().unwrap();
    let now = "2026-11-27T12:00:00.000Z";
    conn.execute(
        "INSERT INTO repositories (repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
         VALUES ('repo-1', 'devhost', '/workspace/cortex/.git', '/workspace/cortex', 'cortex', ?1, ?1)",
        [now],
    )
    .unwrap();
    let repo_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO repository_worktrees
         (worktree_key, repository_id, hostname, path, git_dir, branch_name, head_sha, dirty, first_seen_at, last_seen_at)
         VALUES ('wt-1', ?1, 'devhost', '/workspace/cortex', '/workspace/cortex/.git', 'main', '1111111111111111111111111111111111111111', 0, ?2, ?2)",
        params![repo_id, now],
    )
    .unwrap();
    let wt_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO git_commits (repository_id, sha, subject, author_name, committed_at, first_observed_at, last_observed_at)
         VALUES (?1, '1111111111111111111111111111111111111111', 'feat: budget test', 'Dev', ?2, ?2, ?2)",
        params![repo_id, now],
    )
    .unwrap();
    let commit_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_runs
         (run_key, native_session_id, tool, hostname, status, status_reason, status_observed_at, started_at, last_activity_at, event_count, freshness_json, metadata_json, created_at, updated_at)
         VALUES ('run-budget-1', 'sess-budget-1', 'claude', 'devhost', 'active', 'test', ?1, ?1, ?1, 1, '{}', '{}', ?1, ?1)",
        [now],
    )
    .unwrap();
    let run_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_run_actors (actor_key, run_id, native_actor_id, actor_type, display_name, started_at, last_activity_at)
         VALUES ('actor-1', ?1, 'primary-1', 'primary', 'claude', ?2, ?2)",
        params![run_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_worktrees (relation_key, run_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, is_primary, first_seen_at, last_seen_at)
         VALUES ('rw-1', ?1, ?2, 'cwd', 'transcript', 'verified', 1.0, 1, ?3, ?3)",
        params![run_id, wt_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_commits (relation_key, run_id, commit_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, first_seen_at, last_seen_at)
         VALUES ('rc-1', ?1, ?2, ?3, 'head_transition', 'git', 'verified', 1.0, ?4, ?4)",
        params![run_id, commit_id, wt_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_events
         (event_key, run_id, observed_at, ingested_at, event_kind, source_kind, source_id, title, summary, payload_json)
         VALUES ('evt-budget-1', ?1, ?2, ?2, 'transcript', 'logs', '1', 'run check', 'checked payload', ?3)",
        params![run_id, now, format!(r#"{{"blob":"{}"}}"#, "x".repeat(256))],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO repository_observations
         (observation_key, repository_id, worktree_id, observed_at, observation_kind, new_head_sha, summary, payload_json)
         VALUES ('obs-budget-1', ?1, ?2, ?3, 'periodic_reconcile', '1111111111111111111111111111111111111111', 'reconciled', ?4)",
        params![repo_id, wt_id, now, format!(r#"{{"blob":"{}"}}"#, "y".repeat(256))],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO otel_spans
         (trace_id, span_id, span_name, span_kind, start_time_unix_nano, end_time_unix_nano, duration_nano, status_code, attributes_json, resource_json, events_json, links_json, received_at)
         VALUES ('0102030405060708090a0b0c0d0e0f10', '0102030405060708', 'agent.step', 1, 1000, 2000, 1000, 1, ?1, '{}', '[]', '[]', ?2)",
        params![format!(r#"{{"blob":"{}"}}"#, "z".repeat(256)), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_trace_relations
         (relation_key, trace_id, span_id, run_id, identifier_namespace, evidence_kind, confidence, reason, projection_version, candidate_count, observed_at)
         VALUES ('tr-1', '0102030405060708090a0b0c0d0e0f10', '0102030405060708', ?1, 'gen_ai.session.id', 'exact_provider_id', 1.0, 'matched', 1, 1, ?2)",
        params![run_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO otel_metric_points
         (point_key, metric_name, instrument_kind, unit, time_unix_nano, attributes_json, resource_json, value_json, received_at)
         VALUES ('mp-budget-1', 'gen_ai.client.token.usage', 'sum', 'tokens', 1000, ?1, '{}', '{\"as_double\":42.0}', ?2)",
        params![format!(r#"{{"blob":"{}"}}"#, "m".repeat(256)), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_stream_outbox
         (outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
         VALUES ('outbox-budget-1', ?1, 'run.updated', '2026-11-28T12:00:00.000Z', ?2, ?3)",
        params![run_id, format!(r#"{{"blob":"{}"}}"#, "o".repeat(256)), now],
    )
    .unwrap();
}

#[tokio::test]
async fn table_group_estimates_report_all_observatory_groups_and_surface_in_status() {
    let (_dir, storage, pool) = test_db("budget-groups.db");
    seed_all_observatory_table_groups(&pool);

    let budget = observatory_detail_budget_bytes(&storage);
    assert_eq!(budget, Some(16 * 1_048_576));

    let estimate = estimate_observatory_storage(&pool, budget).unwrap();
    assert!(!estimate.detail_blocked);
    assert_eq!(estimate.groups.len(), 6);

    let by_group: BTreeMap<&str, (&str, u64, u64)> = estimate
        .groups
        .iter()
        .map(|g| {
            (
                g.group.as_str(),
                (g.classification.as_str(), g.row_count, g.estimated_bytes),
            )
        })
        .collect();
    assert_eq!(by_group["stream_outbox"].0, "detail");
    assert_eq!(by_group["stream_outbox"].1, 1);
    assert!(by_group["stream_outbox"].2 > 256);
    assert_eq!(by_group["otel_metrics"].0, "detail");
    assert_eq!(by_group["otel_metrics"].1, 1);
    assert_eq!(by_group["otel_spans"].0, "detail");
    assert_eq!(by_group["otel_spans"].1, 2); // span + trace relation
    assert_eq!(by_group["run_events"].0, "detail");
    assert_eq!(by_group["run_events"].1, 1);
    assert_eq!(by_group["repository_observations"].0, "detail");
    assert_eq!(by_group["repository_observations"].1, 1);
    assert_eq!(by_group["runs_and_topology"].0, "summary");
    // 7 seeded rows + 8 default cursor rows inserted by migration 45.
    assert_eq!(by_group["runs_and_topology"].1, 15);
    assert_eq!(estimate.detail_rows, 6);
    assert_eq!(
        estimate.total_bytes,
        estimate.detail_bytes + estimate.summary_bytes
    );

    // Also surfaced via CortexService::db_status and observatory_status.
    let service = CortexService::new(Arc::clone(&pool), storage);
    let db_status = service.db_status().await.unwrap();
    let reported = db_status.observatory_storage.expect("observatory_storage");
    assert_eq!(reported.groups.len(), 6);
    assert_eq!(reported.detail_rows, 6);

    let obs_cfg = AgentObservatoryConfig {
        enabled: true,
        ..AgentObservatoryConfig::default()
    };
    let obs_status = service
        .observatory_status(&obs_cfg, StreamHub::new(&obs_cfg.stream).status())
        .await
        .unwrap();
    let proj_storage = obs_status
        .projector
        .storage_estimate
        .expect("projector.storage_estimate");
    assert_eq!(proj_storage.groups.len(), 6);
    assert!(
        !obs_status
            .warnings
            .contains(&"observatory_detail_storage_blocked".to_string())
    );
}

#[tokio::test]
async fn tiny_detail_budget_blocks_detail_writes_without_blocking_canonical_logs_or_advancing_cursors()
 {
    let (_dir, storage, pool) = test_db("tiny-budget.db");
    seed_all_observatory_table_groups(&pool);

    // Global DB is tiny (< 64 MiB), so canonical write_blocked is FALSE,
    // while a tiny 64-byte detail budget trips observatory_detail_blocked = TRUE.
    let outcome = enforce_storage_budget(&pool, &storage).unwrap();
    assert!(!outcome.write_blocked);
    let budget_state = evaluate_storage_budget_state(&pool, &storage, &outcome, Some(64)).unwrap();
    assert!(!budget_state.write_blocked);
    assert!(budget_state.observatory_detail_blocked);
    assert!(budget_state.detail_writes_blocked());

    let shared_storage = Arc::new(Mutex::new(Some(budget_state)));
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let ingest = crate::ingest::IngestTx::from_sender_for_test(tx);
    let counters = Arc::new(OtlpCounters::default());
    let otlp_state = OtlpState::new(ingest, None, Arc::clone(&counters), AuthPolicy::LoopbackDev)
        .with_trace_ingest(
            Arc::clone(&pool),
            Arc::clone(&shared_storage),
            AgentObservatoryPrivacyConfig::default(),
        );
    let app =
        otlp_router(otlp_state).layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 45000))));

    // 1. Canonical OTLP /v1/logs STILL SUCCEEDS when only observatory detail is blocked.
    let log_req = ExportLogsServiceRequest {
        resource_logs: vec![ResourceLogs {
            resource: Some(Resource {
                attributes: vec![KeyValue {
                    key: "service.name".into(),
                    value: Some(AnyValue {
                        value: Some(OtlpVal::StringValue("claude-code".into())),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            scope_logs: vec![ScopeLogs {
                log_records: vec![LogRecord {
                    body: Some(AnyValue {
                        value: Some(OtlpVal::StringValue("canonical log accepted".into())),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    let log_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/logs")
                .header(header::CONTENT_TYPE, "application/x-protobuf")
                .body(Body::from(log_req.encode_to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(log_resp.status(), StatusCode::OK);
    // The test ingest bridge forwards on its own thread, so wait for delivery.
    let delivered = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv()).await;
    assert!(
        matches!(delivered, Ok(Some(_))),
        "canonical log batch must reach ingest channel"
    );
    assert_eq!(counters.logs_received.load(Ordering::Relaxed), 1);

    // Direct canonical log persistence into SQLite also succeeds.
    insert_logs_batch(
        &pool,
        &[LogBatchEntry {
            timestamp: "2026-11-27T12:05:00.000Z".into(),
            hostname: "devhost".into(),
            facility: Some("ai".into()),
            severity: "info".into(),
            app_name: Some("claude".into()),
            process_id: None,
            message: "pending transcript row".into(),
            raw: "pending transcript row".into(),
            source_ip: "127.0.0.1".into(),
            docker_checkpoint: None,
            ai_tool: Some("claude".into()),
            ai_project: Some("/workspace/cortex".into()),
            ai_session_id: Some("sess-held-cursor".into()),
            ai_transcript_path: Some("/workspace/cortex/.claude/held.jsonl".into()),
            metadata_json: Some(r#"{"role":"assistant"}"#.into()),
            http_status: None,
            auth_outcome: None,
            dns_blocked: None,
            event_action: None,
            parse_error: None,
        }],
    )
    .unwrap();

    // 2. OTLP /v1/traces returns partial success (rejected_spans=1) and bumps traces_backpressure.
    let spans_before: i64 = pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM otel_spans", [], |r| r.get(0))
        .unwrap();
    let trace_req = ExportTraceServiceRequest {
        resource_spans: vec![ResourceSpans {
            scope_spans: vec![ScopeSpans {
                spans: vec![Span {
                    trace_id: vec![2; 16],
                    span_id: vec![3; 8],
                    name: "blocked.span".into(),
                    start_time_unix_nano: 1_700_000_000_000_000_000,
                    end_time_unix_nano: 1_700_000_001_000_000_000,
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    let trace_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/traces")
                .header(header::CONTENT_TYPE, "application/x-protobuf")
                .body(Body::from(trace_req.encode_to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(trace_resp.status(), StatusCode::OK);
    let trace_body = to_bytes(trace_resp.into_body(), usize::MAX).await.unwrap();
    let decoded = ExportTraceServiceResponse::decode(trace_body).unwrap();
    let partial = decoded.partial_success.expect("trace partial_success");
    assert_eq!(partial.rejected_spans, 1);
    assert!(partial.error_message.contains("storage budget"));
    assert_eq!(counters.traces_backpressure.load(Ordering::Relaxed), 1);
    let spans_after: i64 = pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM otel_spans", [], |r| r.get(0))
        .unwrap();
    assert_eq!(spans_after, spans_before);

    // 3. OTLP /v1/metrics returns retryable 503 + Retry-After and bumps metrics_backpressure.
    let metrics_before: i64 = pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM otel_metric_points", [], |r| r.get(0))
        .unwrap();
    let metric_req = ExportMetricsServiceRequest {
        resource_metrics: vec![ResourceMetrics {
            scope_metrics: vec![ScopeMetrics {
                metrics: vec![Metric {
                    name: "gen_ai.client.token.usage".into(),
                    unit: "tokens".into(),
                    data: Some(metric::Data::Sum(Sum {
                        data_points: vec![NumberDataPoint {
                            time_unix_nano: 1_700_000_000_000_000_000,
                            value: Some(number_data_point::Value::AsInt(7)),
                            ..Default::default()
                        }],
                        aggregation_temporality: 2,
                        is_monotonic: true,
                    })),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        }],
    };
    let metric_resp = app
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/v1/metrics")
                .header(header::CONTENT_TYPE, "application/x-protobuf")
                .body(Body::from(metric_req.encode_to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(metric_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(metric_resp.headers().get(header::RETRY_AFTER).unwrap(), "1");
    assert_eq!(counters.metrics_backpressure.load(Ordering::Relaxed), 1);
    let metrics_after: i64 = pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM otel_metric_points", [], |r| r.get(0))
        .unwrap();
    assert_eq!(metrics_after, metrics_before);

    // 4. Projector holds every source cursor unchanged while detail writes are blocked.
    let cycle = run_projection_cycle_with_budget(&pool, 100, 1_048_576, &shared_storage);
    assert!(cycle.storage_blocked);
    assert!(!cycle.healthy);
    assert_eq!(cycle.projected, 0);
    assert!(cycle.blocked_pending_rows >= 1);
    assert_eq!(projection_cursor(&pool, "logs").unwrap(), "");
    assert_eq!(projection_cursor(&pool, "otel_spans").unwrap(), "");

    // Record the projector degraded health string and verify observatory_status flags it.
    record_projection_health(
        &pool,
        "projector",
        "degraded",
        &format!(
            "storage_budget_blocked=true,blocked_cycles=1,blocked_pending_rows={},retry_policy=hold_cursor_until_budget_recovers",
            cycle.blocked_pending_rows
        ),
    )
    .unwrap();
    let service = CortexService::new(Arc::clone(&pool), storage);
    let obs_cfg = AgentObservatoryConfig {
        enabled: true,
        ..AgentObservatoryConfig::default()
    };
    let obs_status = service
        .observatory_status(&obs_cfg, StreamHub::new(&obs_cfg.stream).status())
        .await
        .unwrap();
    assert!(
        obs_status
            .warnings
            .contains(&"observatory_detail_storage_blocked".to_string())
    );
    assert!(
        obs_status
            .warnings
            .contains(&"projector_unhealthy".to_string())
    );

    // 5. Once detail budget recovers, projector resumes from the held cursor with zero data loss.
    shared_storage
        .lock()
        .as_mut()
        .unwrap()
        .observatory_detail_blocked = false;
    let recovered = run_projection_cycle_with_budget(&pool, 100, 1_048_576, &shared_storage);
    assert!(!recovered.storage_blocked);
    assert!(recovered.healthy);
    assert!(recovered.projected >= 1);
    assert_eq!(projection_cursor(&pool, "logs").unwrap(), "1");
    let projected_run: i64 = pool
        .get()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM agent_runs WHERE native_session_id = 'sess-held-cursor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(projected_run, 1);
}
