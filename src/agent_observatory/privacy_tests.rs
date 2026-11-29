use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::connect_info::MockConnectInfo;
use axum::http::{Method, Request, StatusCode, header};
use rusqlite::params;
use serde_json::json;
use tower::util::ServiceExt;

use super::{REDACTED, hash_email_str, sanitize_json_value};
use crate::agent_observatory::stream::{Filter, StreamHub};
use crate::api::{ApiState, router as api_router};
use crate::app::CortexService;
use crate::config::{
    AgentObservatoryConfig, AgentObservatoryPrivacyConfig, ApiConfig, McpConfig,
    NotificationsConfig, Secret, StorageConfig,
};
use crate::db::{self, DbPool, init_pool};
use crate::mcp::tools::execute_tool;
use crate::mcp::{AppState, AuthPolicy};
use crate::observability::RuntimeObservability;
use crate::otlp::OtlpCounters;
use crate::web_app;

const SECRET_CANARY: &str = "sk-live-canary-secret-999988887777";
const BEARER_CANARY: &str = "Bearer canary-bearer-token-55554444";
const PROMPT_CANARY: &str = "CANARY_PROMPT_BODY_SECRET_TEXT";
const TOOL_CANARY: &str = "CANARY_TOOL_ARG_PAYLOAD_TEXT";
const CMD_KEYWORD: &str = "canary_curl_probe";
const PATH_CANARY: &str = "/home/canaryuser/private-project/src/main.rs";
const AUTHOR_CANARY: &str = "Canary Author Person";
const EMAIL_CANARY: &str = "canary.person@example.test";

fn seed_canary_db(pool: &DbPool) {
    let conn = pool.get().unwrap();
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let now = now.as_str();
    conn.execute(
        "INSERT INTO repositories (repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
         VALUES ('repo-priv-1', 'devhost', '/home/canaryuser/private-project/.git', ?1, 'private-project', ?2, ?2)",
        params![PATH_CANARY, now],
    )
    .unwrap();
    let repo_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO repository_worktrees
         (worktree_key, repository_id, hostname, path, git_dir, branch_name, head_sha, dirty, first_seen_at, last_seen_at)
         VALUES ('wt-priv-1', ?1, 'devhost', ?2, '/home/canaryuser/private-project/.git', 'main', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', 0, ?3, ?3)",
        params![repo_id, PATH_CANARY, now],
    )
    .unwrap();
    let wt_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO git_commits (repository_id, sha, subject, author_name, committed_at, changed_paths_json, first_observed_at, last_observed_at)
         VALUES (?1, 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb', ?2, ?3, ?4, ?5, ?4, ?4)",
        params![
            repo_id,
            format!("fix: rotated {SECRET_CANARY}"),
            AUTHOR_CANARY,
            now,
            json!([PATH_CANARY]).to_string(),
        ],
    )
    .unwrap();
    let commit_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_runs
         (run_key, native_session_id, tool, hostname, primary_worktree_id, transcript_path, status, status_reason, status_observed_at, started_at, last_activity_at, event_count, freshness_json, metadata_json, created_at, updated_at)
         VALUES ('run-priv-1', 'sess-priv-1', 'claude', 'devhost', ?1, ?2, 'active', ?3, ?4, ?4, ?4, 1, '{}', '{}', ?4, ?4)",
        params![
            wt_id,
            PATH_CANARY,
            format!("using {BEARER_CANARY}"),
            now,
        ],
    )
    .unwrap();
    let run_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_run_actors (actor_key, run_id, native_actor_id, actor_type, display_name, started_at, last_activity_at)
         VALUES ('actor-priv-1', ?1, 'primary-1', 'primary', ?2, ?3, ?3)",
        params![run_id, EMAIL_CANARY, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_worktrees (relation_key, run_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, is_primary, first_seen_at, last_seen_at)
         VALUES ('rw-priv-1', ?1, ?2, 'cwd', 'transcript', 'verified', 1.0, 1, ?3, ?3)",
        params![run_id, wt_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_commits (relation_key, run_id, commit_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, first_seen_at, last_seen_at)
         VALUES ('rc-priv-1', ?1, ?2, ?3, 'head_transition', 'git', 'verified', 1.0, ?4, ?4)",
        params![run_id, commit_id, wt_id, now],
    )
    .unwrap();

    let canary_payload = json!({
        "gen_ai.prompt": PROMPT_CANARY,
        "gen_ai.tool.call.arguments": TOOL_CANARY,
        "command": format!("{CMD_KEYWORD} --token {SECRET_CANARY} {BEARER_CANARY}"),
        "transcript_path": PATH_CANARY,
        "user.name": AUTHOR_CANARY,
        "user.email": EMAIL_CANARY,
    })
    .to_string();

    conn.execute(
        "INSERT INTO agent_run_events
         (event_key, run_id, worktree_id, commit_id, observed_at, ingested_at, event_kind, source_kind, source_id, title, summary, payload_json)
         VALUES ('evt-priv-1', ?1, ?2, ?3, ?4, ?4, 'command', 'logs', '1', ?5, ?6, ?7)",
        params![
            run_id,
            wt_id,
            commit_id,
            now,
            format!("{CMD_KEYWORD} {SECRET_CANARY}"),
            format!("ran {CMD_KEYWORD} with {BEARER_CANARY}"),
            canary_payload,
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO otel_spans
         (trace_id, span_id, span_name, span_kind, start_time_unix_nano, end_time_unix_nano, duration_nano, status_code, run_id, attributes_json, resource_json, events_json, links_json, received_at)
         VALUES ('2122232425262728292a2b2c2d2e2f30', '2122232425262728', 'agent.priv.span', 1, 1000, 2000, 1000, 1, ?1, ?2, '{}', '[]', '[]', ?3)",
        params![run_id, canary_payload, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_trace_relations
         (relation_key, trace_id, span_id, run_id, identifier_namespace, evidence_kind, confidence, reason, projection_version, candidate_count, observed_at)
         VALUES ('tr-priv-1', '2122232425262728292a2b2c2d2e2f30', '2122232425262728', ?1, 'gen_ai.session.id', 'exact_provider_id', 1.0, 'matched', 1, 1, ?2)",
        params![run_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_stream_outbox
         (outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
         VALUES ('outbox-priv-1', ?1, 'run.updated', '2099-01-01T00:00:00.000Z', ?2, ?3)",
        params![run_id, canary_payload, now],
    )
    .unwrap();
}

async fn collect_all_surface_outputs(
    privacy: AgentObservatoryPrivacyConfig,
) -> (String, String, String, String, String) {
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageConfig::for_test(dir.path().join("privacy-matrix.db"));
    let pool = Arc::new(init_pool(&storage).unwrap());
    seed_canary_db(&pool);

    let obs_cfg = AgentObservatoryConfig {
        enabled: true,
        privacy: privacy.clone(),
        ..AgentObservatoryConfig::default()
    };
    let service =
        CortexService::new(Arc::clone(&pool), storage).with_observatory_config(obs_cfg.clone());
    let hub = StreamHub::new(&obs_cfg.stream)
        .with_timing(Duration::from_millis(20), Duration::from_secs(5));

    // 1. REST surface: runs, run detail, events (include=payload), telemetry, repositories
    let api_state = ApiState::new(
        service.clone(),
        ApiConfig {
            api_token: Secret(Some("read-token".into())),
            ..ApiConfig::default()
        },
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
    .with_agent_observatory((&obs_cfg, hub.clone()));
    let app = api_router(api_state)
        .unwrap()
        .layer(MockConnectInfo(SocketAddr::from(([127, 0, 0, 1], 55000))));

    let mut rest_blobs = Vec::new();
    for uri in [
        "/api/agent-runs",
        "/api/agent-runs/run-priv-1",
        "/api/agent-runs/run-priv-1/events?include=payload",
        "/api/agent-runs/run-priv-1/telemetry",
        "/api/repositories",
    ] {
        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::GET)
                    .uri(uri)
                    .header(header::AUTHORIZATION, "Bearer read-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "REST {uri} failed");
        let body = to_bytes(resp.into_body(), usize::MAX).await.unwrap();
        rest_blobs.push(String::from_utf8_lossy(&body).into_owned());
    }
    let rest_out = rest_blobs.join("\n");

    // 2. SSE stream surface
    let mut sub = hub
        .subscribe(service.clone(), Some(0), Filter::default())
        .expect("subscribe");
    let frame = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .unwrap()
        .expect("sse frame");
    let sse_out = frame.data;

    // 3. MCP surface: agent_runs, agent_run, agent_run_events (include=payload)
    let mcp_state = AppState {
        service: service.clone(),
        config: McpConfig::default(),
        notifications_config: NotificationsConfig::default(),
        otlp_counters: Arc::new(OtlpCounters::default()),
        auth_policy: AuthPolicy::LoopbackDev,
        observability: Arc::new(RuntimeObservability::default()),
        observatory_config: obs_cfg.clone(),
        observatory_stream: hub,
    };
    let mcp_runs = execute_tool(&mcp_state, "cortex", json!({"action": "agent_runs"}), None)
        .await
        .unwrap();
    let mcp_run = execute_tool(
        &mcp_state,
        "cortex",
        json!({"action": "agent_run", "run_key": "run-priv-1"}),
        None,
    )
    .await
    .unwrap();
    let mcp_events = execute_tool(
        &mcp_state,
        "cortex",
        json!({"action": "agent_run_events", "run_key": "run-priv-1", "include": "payload"}),
        None,
    )
    .await
    .unwrap();
    let mcp_out = format!("{mcp_runs}\n{mcp_run}\n{mcp_events}");

    // 4. CLI JSON output (service reads serialized directly as `cortex agents ... --json`)
    let cli_detail =
        serde_json::to_string(&service.observatory_run("run-priv-1".into()).await.unwrap())
            .unwrap();
    let cli_events = serde_json::to_string(
        &service
            .observatory_events(
                "run-priv-1".into(),
                db::agent_observatory::AgentEventQuery {
                    include_payload: true,
                    ..Default::default()
                },
                None,
                50,
                false,
            )
            .await
            .unwrap(),
    )
    .unwrap();
    let cli_out = format!("{cli_detail}\n{cli_events}");

    // 5. Embedded HTML surface (/app/agents/)
    let html_resp = web_app::router()
        .oneshot(
            Request::builder()
                .method(Method::GET)
                .uri("/app/agents/")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let html_bytes = to_bytes(html_resp.into_body(), usize::MAX).await.unwrap();
    let html_out = String::from_utf8_lossy(&html_bytes).into_owned();

    (rest_out, sse_out, mcp_out, cli_out, html_out)
}

#[tokio::test]
async fn privacy_matrix_enforces_redaction_hashing_and_scrubbing_across_all_surfaces() {
    let expected_email_hash = hash_email_str(EMAIL_CANARY);

    // Case 1: Default privacy config (prompt=false, tool=false, command=true, paths=true, user=false, hash_email=true)
    let (rest, sse, mcp, cli, html) =
        collect_all_surface_outputs(AgentObservatoryPrivacyConfig::default()).await;
    for (surface, text) in [
        ("REST", &rest),
        ("SSE", &sse),
        ("MCP", &mcp),
        ("CLI", &cli),
        ("HTML", &html),
    ] {
        assert!(
            !text.contains(SECRET_CANARY),
            "{surface} leaked secret canary"
        );
        assert!(
            !text.contains(BEARER_CANARY),
            "{surface} leaked bearer canary"
        );
        assert!(
            !text.contains(PROMPT_CANARY),
            "{surface} leaked prompt canary"
        );
        assert!(!text.contains(TOOL_CANARY), "{surface} leaked tool canary");
        assert!(
            !text.contains(AUTHOR_CANARY),
            "{surface} leaked author canary"
        );
        assert!(
            !text.contains(EMAIL_CANARY),
            "{surface} leaked raw email canary"
        );
    }
    // Under defaults: command keyword preserved (with secrets scrubbed), paths preserved, email hashed.
    assert!(rest.contains(CMD_KEYWORD));
    assert!(rest.contains(PATH_CANARY));
    assert!(rest.contains(&expected_email_hash));
    assert!(sse.contains(&expected_email_hash));
    assert!(mcp.contains(CMD_KEYWORD));
    assert!(cli.contains(CMD_KEYWORD));

    // Case 2: Strictest config (all false + hash_email=true) — commands & paths ALSO redacted.
    let strictest = AgentObservatoryPrivacyConfig {
        include_prompt_content: false,
        include_tool_content: false,
        include_command_content: false,
        include_paths: false,
        include_user_identity: false,
        hash_email: true,
    };
    let (rest, sse, mcp, cli, html) = collect_all_surface_outputs(strictest).await;
    for (surface, text) in [
        ("REST", &rest),
        ("SSE", &sse),
        ("MCP", &mcp),
        ("CLI", &cli),
        ("HTML", &html),
    ] {
        assert!(!text.contains(SECRET_CANARY), "{surface} leaked secret");
        assert!(!text.contains(BEARER_CANARY), "{surface} leaked bearer");
        assert!(!text.contains(PROMPT_CANARY), "{surface} leaked prompt");
        assert!(!text.contains(TOOL_CANARY), "{surface} leaked tool");
        assert!(!text.contains(CMD_KEYWORD), "{surface} leaked command");
        assert!(!text.contains(PATH_CANARY), "{surface} leaked path");
        assert!(!text.contains(AUTHOR_CANARY), "{surface} leaked author");
        assert!(!text.contains(EMAIL_CANARY), "{surface} leaked raw email");
    }

    // Case 3: Permissive with email hashing (prompt/tool/command/paths/user=true, hash_email=true)
    // Secrets STILL scrubbed and raw email STILL hashed.
    let permissive_hashed = AgentObservatoryPrivacyConfig {
        include_prompt_content: true,
        include_tool_content: true,
        include_command_content: true,
        include_paths: true,
        include_user_identity: true,
        hash_email: true,
    };
    let (rest, sse, mcp, cli, _html) = collect_all_surface_outputs(permissive_hashed).await;
    for (surface, text) in [("REST", &rest), ("SSE", &sse), ("MCP", &mcp), ("CLI", &cli)] {
        assert!(!text.contains(SECRET_CANARY), "{surface} leaked secret");
        assert!(!text.contains(BEARER_CANARY), "{surface} leaked bearer");
        assert!(!text.contains(EMAIL_CANARY), "{surface} leaked raw email");
        assert!(
            text.contains(PROMPT_CANARY),
            "{surface} missing allowed prompt"
        );
        assert!(text.contains(TOOL_CANARY), "{surface} missing allowed tool");
        assert!(
            text.contains(AUTHOR_CANARY),
            "{surface} missing allowed author"
        );
        assert!(
            text.contains(&expected_email_hash),
            "{surface} missing email hash"
        );
    }

    // Case 4: Raw email opt-out (all true, hash_email=false) — non-secret fields allowed, secrets STILL scrubbed.
    let raw_email = AgentObservatoryPrivacyConfig {
        include_prompt_content: true,
        include_tool_content: true,
        include_command_content: true,
        include_paths: true,
        include_user_identity: true,
        hash_email: false,
    };
    let (rest, sse, mcp, cli, _html) = collect_all_surface_outputs(raw_email).await;
    for (surface, text) in [("REST", &rest), ("SSE", &sse), ("MCP", &mcp), ("CLI", &cli)] {
        assert!(!text.contains(SECRET_CANARY), "{surface} leaked secret");
        assert!(!text.contains(BEARER_CANARY), "{surface} leaked bearer");
        assert!(
            text.contains(EMAIL_CANARY),
            "{surface} missing opted-in email"
        );
    }
}

#[test]
fn sanitize_json_value_redacts_and_scrubs_nested_fields() {
    let input = json!({
        "nested": {
            "prompt": PROMPT_CANARY,
            "tool_input": TOOL_CANARY,
            "cmd": format!("{CMD_KEYWORD} --token {SECRET_CANARY}"),
            "author_email": EMAIL_CANARY,
            "author_name": AUTHOR_CANARY,
        }
    });
    let out = sanitize_json_value(input, &AgentObservatoryPrivacyConfig::default());
    assert_eq!(out["nested"]["prompt"], REDACTED);
    assert_eq!(out["nested"]["tool_input"], REDACTED);
    assert_eq!(out["nested"]["author_name"], REDACTED);
    assert_eq!(out["nested"]["author_email"], hash_email_str(EMAIL_CANARY));
    let cmd = out["nested"]["cmd"].as_str().unwrap();
    assert!(cmd.contains(CMD_KEYWORD));
    assert!(!cmd.contains(SECRET_CANARY));
}
