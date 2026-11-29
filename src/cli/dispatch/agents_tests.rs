use std::path::PathBuf;
use std::time::Duration;

use cortex::agent_observatory::stream::{Frame, StreamHub};
use cortex::app::CortexService;
use cortex::config::{AgentObservatoryConfig, ApiConfig, Config, NotificationsConfig};
use cortex::mcp::AuthPolicy;
use cortex::runtime::RuntimeCore;
use cortex::stream::CursorKeys;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::cli::args::AgentsWatchArgs;
use crate::cli::dispatch::agents_watch::{SseParser, run_agents_watch_with};
use crate::cli::http_client::HttpClient;
use crate::cli::output::agents::format_watch_frame;

struct TestObservatoryCli {
    service: CortexService,
    db_path: PathBuf,
    obs_config: AgentObservatoryConfig,
    _dir: tempfile::TempDir,
}

impl TestObservatoryCli {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("cli-agents.db");
        let mut cfg = Config::default();
        cfg.storage.db_path = db_path.clone();
        cfg.storage.pool_size = 4;
        cfg.mcp.no_auth = true;
        cfg.agent_observatory.enabled = true;
        cfg.agent_observatory.stream.max_clients = 16;
        let obs_config = cfg.agent_observatory.clone();
        let runtime = RuntimeCore::query_only(cfg).await.unwrap();
        let service = runtime.service();
        Self {
            service,
            db_path,
            obs_config,
            _dir: dir,
        }
    }

    fn seed_fixture(&self) -> (i64, i64, i64) {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        conn.execute(
            "INSERT INTO repositories(repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
             VALUES ('repo:alpha', 'devhost', '/repos/alpha/.git', '/repos/alpha', 'alpha', '2026-08-21T10:00:00Z', '2026-08-21T12:00:00Z')",
            [],
        )
        .unwrap();
        let repo_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO repository_worktrees(worktree_key, repository_id, hostname, path, git_dir, branch_name, first_seen_at, last_seen_at)
             VALUES ('wt:alpha', ?1, 'devhost', '/repos/alpha', '/repos/alpha/.git', 'feat/ao-064', '2026-08-21T10:00:00Z', '2026-08-21T12:00:00Z')",
            [repo_id],
        )
        .unwrap();
        let wt_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO agent_runs(
                run_key, native_session_id, tool, provider_tool, hostname,
                status, status_reason, status_observed_at, started_at, last_activity_at,
                primary_worktree_id, primary_branch, event_count, error_count, freshness_json
             ) VALUES (
                'claude:devhost:sess/1', 'sess/1', 'claude', 'claude', 'devhost',
                'active', 'active_signal', '2026-08-21T12:00:00Z', '2026-08-21T11:00:00Z', '2026-08-21T12:00:00Z',
                ?1, 'feat/ao-064', 2, 0, '{}'
             )",
            [wt_id],
        )
        .unwrap();
        let run_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO agent_run_worktrees(
                relation_key, run_id, worktree_id, evidence_kind, evidence_source,
                trust_level, confidence, is_primary, first_seen_at, last_seen_at
             ) VALUES (
                'rel:1', ?1, ?2, 'command_cwd', 'agent-command',
                'verified', 0.98, 1, '2026-08-21T11:00:00Z', '2026-08-21T12:00:00Z'
             )",
            rusqlite::params![run_id, wt_id],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_run_events(
                event_key, run_id, observed_at, ingested_at, event_kind, source_kind, source_id,
                severity, title, summary, payload_json
             ) VALUES (
                'evt:1', ?1, '2026-08-21T12:00:01Z', '2026-08-21T12:00:01Z', 'command', 'logs', '1',
                'info', '', 'cargo test --bin cortex', '{\"cmd\":\"cargo test\"}'
             )",
            [run_id],
        )
        .unwrap();
        (repo_id, wt_id, run_id)
    }

    fn seed_outbox_event(
        &self,
        run_id: i64,
        outbox_key: &str,
        event_name: &str,
        summary: &str,
    ) -> i64 {
        let conn = rusqlite::Connection::open(&self.db_path).unwrap();
        let payload = json!({ "summary": summary }).to_string();
        conn.execute(
            "INSERT INTO agent_stream_outbox(
                outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at
             ) VALUES (
                ?1, ?2, ?3, '2099-01-01T00:00:00Z', ?4,
                strftime('%Y-%m-%dT%H:%M:%fZ', 'now')
             )",
            rusqlite::params![outbox_key, run_id, event_name, payload],
        )
        .unwrap();
        conn.last_insert_rowid()
    }
}

#[test]
fn sse_parser_handles_split_chunks_crlf_comments_and_multiline_data() {
    let mut parser = SseParser::default();
    let part1 = b": keepalive\r\nretry: 3000\r\nid: 10\r\nevent: run.event\r\ndata: {\"a\":";
    let part2 = b"1}\r\n\r\nid: 11\nevent: run.status\ndata: line1\ndata: line2\n\n";
    let f1 = parser.push_chunk(part1);
    assert!(f1.is_empty());
    let f2 = parser.push_chunk(part2);
    assert_eq!(f2.len(), 2);
    assert_eq!(
        f2[0],
        Frame {
            id: "10".into(),
            event: "run.event".into(),
            data: "{\"a\":1}".into(),
        }
    );
    assert_eq!(
        f2[1],
        Frame {
            id: "11".into(),
            event: "run.status".into(),
            data: "line1\nline2".into(),
        }
    );
}

#[allow(clippy::field_reassign_with_default)]
#[tokio::test]
async fn golden_table_and_json_outputs_are_bounded_and_match_between_local_and_http() {
    let h = TestObservatoryCli::new().await;
    let (_repo_id, _wt_id, _run_id) = h.seed_fixture();

    let hub = StreamHub::new(&h.obs_config.stream);
    let token = "ao064-test-token";
    let mut api_cfg = ApiConfig::default();
    api_cfg.api_token = cortex::config::Secret(Some(token.to_string()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let api_state = cortex::api::ApiState::new(
        h.service.clone(),
        api_cfg,
        addr.port(),
        true,
        Vec::new(),
        AuthPolicy::Mounted { auth_state: None },
        false,
        NotificationsConfig::default(),
        CursorKeys::resolved(None, &[], true).unwrap(),
        cortex::api::resolved_integration_profile(&Config::default()).unwrap(),
    )
    .unwrap()
    .with_agent_observatory((&h.obs_config, hub));
    let app = cortex::api::router(api_state).unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let local = CliMode::Local(h.service.clone());
    let http = CliMode::Http(
        HttpClient::discover(
            Some(format!("http://localhost:{}", addr.port())),
            Some(token.to_string()),
        )
        .unwrap(),
    );

    // 1. list: Local and HTTP produce identical runs + valid table output
    let local_runs = fetch_agents_list(&local, AgentsListArgs::default())
        .await
        .unwrap();
    let http_runs = fetch_agents_list(&http, AgentsListArgs::default())
        .await
        .unwrap();
    assert_eq!(local_runs.runs, http_runs.runs);
    let runs_table = format_runs_table(&local_runs);
    assert!(runs_table.contains("STATUS"));
    assert!(runs_table.contains("claude:devhost:sess/1"));
    assert!(runs_table.contains("feat/ao-064"));
    assert!(runs_table.contains("truncated=false"));

    // 2. show: run_key containing `/` and `:` round-trips cleanly over HTTP
    let show_args = AgentsShowArgs {
        run_key: "claude:devhost:sess/1".into(),
        json: true,
    };
    let local_detail = fetch_agents_show(&local, show_args.clone()).await.unwrap();
    let http_detail = fetch_agents_show(&http, show_args).await.unwrap();
    assert_eq!(local_detail.run, http_detail.run);
    assert_eq!(
        local_detail.latest_stream_cursor,
        http_detail.latest_stream_cursor
    );
    let detail_text = format_run_detail(&local_detail);
    assert!(detail_text.contains("run_key: claude:devhost:sess/1"));
    assert!(detail_text.contains("status: active (active_signal)"));

    // 3. events: payload opt-in & order work identically across Local and HTTP
    let ev_args = AgentsEventsArgs {
        run_key: "claude:devhost:sess/1".into(),
        kinds: vec!["command".into()],
        severity_min: None,
        actor_key: None,
        trace_id: None,
        query: None,
        since: None,
        until: None,
        include_payload: true,
        asc: true,
        cursor: None,
        limit: Some(10),
        json: false,
    };
    let local_events = fetch_agents_events(&local, ev_args.clone()).await.unwrap();
    let http_events = fetch_agents_events(&http, ev_args).await.unwrap();
    assert_eq!(local_events.events, http_events.events);
    let events_table = format_events_table(&local_events);
    assert!(events_table.contains("cargo test --bin cortex"));
    assert!(events_table.contains("payload:"));

    // 4. repositories
    let local_repos = fetch_agents_repositories(&local, AgentsRepositoriesArgs::default())
        .await
        .unwrap();
    let http_repos = fetch_agents_repositories(&http, AgentsRepositoriesArgs::default())
        .await
        .unwrap();
    assert_eq!(local_repos.repositories, http_repos.repositories);
    let repos_table = format_repositories_table(&local_repos);
    assert!(repos_table.contains("alpha"));
    assert!(repos_table.contains("/repos/alpha"));

    // 5. status
    let local_status = fetch_agents_status(&local, AgentsStatusArgs::default())
        .await
        .unwrap();
    let http_status = fetch_agents_status(&http, AgentsStatusArgs::default())
        .await
        .unwrap();
    assert_eq!(local_status.enabled, http_status.enabled);
    assert_eq!(local_status.schema_version, http_status.schema_version);
    assert_eq!(
        local_status.projection_version,
        http_status.projection_version
    );
    let status_text = format_status(&local_status);
    assert!(status_text.contains("Agent Observatory: enabled=true"));
    assert!(status_text.contains("stream: active_clients=0/16"));

    // 6. watch frame formatting guarantees compact single-line JSON and bounded text
    let long_summary = "x".repeat(200);
    let frame = Frame {
        id: "7".into(),
        event: "run.event".into(),
        data: json!({
            "id": "7",
            "event": "run.event",
            "entity_type": "run",
            "entity_key": "claude:devhost:sess/1",
            "run_key": "claude:devhost:sess/1",
            "occurred_at": "2026-08-21T12:00:05Z",
            "data": { "summary": long_summary }
        })
        .to_string(),
    };
    let json_line = format_watch_frame(&frame, true).unwrap();
    assert!(!json_line.contains('\n'));
    let parsed: Value = serde_json::from_str(&json_line).unwrap();
    assert_eq!(parsed["id"], "7");
    let human_line = format_watch_frame(&frame, false).unwrap();
    assert!(!human_line.contains('\n'));
    assert!(human_line.contains('…'));

    server.abort();
}

#[allow(clippy::field_reassign_with_default)]
#[tokio::test]
async fn real_local_server_and_in_process_watch_emit_each_event_once_and_exit_zero_on_cancel() {
    let h = TestObservatoryCli::new().await;
    let (_repo_id, _wt_id, run_id) = h.seed_fixture();
    let first_id = h.seed_outbox_event(run_id, "outbox:1", "run.event", "first-step");
    let second_id = h.seed_outbox_event(run_id, "outbox:2", "run.event", "second-step");
    assert!(second_id > first_id);

    let hub = StreamHub::new(&h.obs_config.stream);
    let token = "ao064-watch-token";
    let mut api_cfg = ApiConfig::default();
    api_cfg.api_token = cortex::config::Secret(Some(token.to_string()));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let api_state = cortex::api::ApiState::new(
        h.service.clone(),
        api_cfg,
        addr.port(),
        true,
        Vec::new(),
        AuthPolicy::Mounted { auth_state: None },
        false,
        NotificationsConfig::default(),
        CursorKeys::resolved(None, &[], true).unwrap(),
        cortex::api::resolved_integration_profile(&Config::default()).unwrap(),
    )
    .unwrap()
    .with_agent_observatory((&h.obs_config, hub.clone()));
    let app = cortex::api::router(api_state).unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. HTTP SSE watch against real local Axum server, replaying after 0 and cancelling cleanly.
    let http = CliMode::Http(
        HttpClient::discover(
            Some(format!("http://localhost:{}", addr.port())),
            Some(token.to_string()),
        )
        .unwrap(),
    );
    let cancel_http = CancellationToken::new();
    let cancel_http_clone = cancel_http.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(350)).await;
        cancel_http_clone.cancel();
    });
    let mut http_buf = Vec::new();
    run_agents_watch_with(
        &http,
        AgentsWatchArgs {
            after: Some(0),
            repository_id: None,
            worktree_id: None,
            run_key: Some("claude:devhost:sess/1".into()),
            json: true,
        },
        &mut http_buf,
        cancel_http.cancelled(),
    )
    .await
    .expect("HTTP watch must exit Ok(()) on Ctrl-C / cancel");

    let http_output = String::from_utf8(http_buf).unwrap();
    let http_lines: Vec<&str> = http_output.lines().collect();
    assert_eq!(
        http_lines.len(),
        2,
        "expected each outbox event emitted once over HTTP SSE, got: {http_output}"
    );
    let e1: Value = serde_json::from_str(http_lines[0]).unwrap();
    let e2: Value = serde_json::from_str(http_lines[1]).unwrap();
    assert_eq!(e1["id"], first_id.to_string());
    assert_eq!(e2["id"], second_id.to_string());
    assert_eq!(e1["data"]["summary"], "first-step");
    assert_eq!(e2["data"]["summary"], "second-step");

    // Allow the server drop handler to release the SSE subscriber permit.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        hub.status().active_clients,
        0,
        "disconnecting HTTP watch must release the server stream slot"
    );

    // 2. Local in-process watch using the same StreamHub implementation.
    let local = CliMode::Local(h.service.clone());
    let cancel_local = CancellationToken::new();
    let cancel_local_clone = cancel_local.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(350)).await;
        cancel_local_clone.cancel();
    });
    let mut local_buf = Vec::new();
    run_agents_watch_with(
        &local,
        AgentsWatchArgs {
            after: Some(0),
            repository_id: None,
            worktree_id: None,
            run_key: Some("claude:devhost:sess/1".into()),
            json: true,
        },
        &mut local_buf,
        cancel_local.cancelled(),
    )
    .await
    .expect("Local watch must exit Ok(()) on Ctrl-C / cancel");

    let local_output = String::from_utf8(local_buf).unwrap();
    let local_lines: Vec<&str> = local_output.lines().collect();
    assert_eq!(
        local_lines.len(),
        2,
        "expected each outbox event emitted once in Local mode, got: {local_output}"
    );
    let l1: Value = serde_json::from_str(local_lines[0]).unwrap();
    let l2: Value = serde_json::from_str(local_lines[1]).unwrap();
    assert_eq!(l1["id"], first_id.to_string());
    assert_eq!(l2["id"], second_id.to_string());

    server.abort();
}
