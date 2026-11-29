use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::agent_observatory::stream::{Filter, StreamHub};
use crate::app::{CortexService, ServiceError};
use crate::config::{AgentObservatoryConfig, McpConfig, StorageConfig};
use crate::db;
use crate::mcp::actions::{action_names, required_scope_for};
use crate::mcp::schemas::tool_definitions;
use crate::mcp::tools::execute_tool;
use crate::mcp::{AppState, AuthPolicy};

struct TestObservatoryMcp {
    state: AppState,
    pool: Arc<db::DbPool>,
    _dir: tempfile::TempDir,
}

impl TestObservatoryMcp {
    fn new(observatory_config: AgentObservatoryConfig) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let storage = StorageConfig::for_test(dir.path().join("mcp-observatory.db"));
        let pool = Arc::new(db::init_pool(&storage).unwrap());
        let stream = StreamHub::new(&observatory_config.stream);
        let state = AppState {
            service: CortexService::new(Arc::clone(&pool), storage),
            config: McpConfig {
                host: "127.0.0.1".into(),
                port: 3100,
                server_name: "cortex".into(),
                no_auth: false,
                trusted_gateway_no_auth: false,
                api_token: crate::config::Secret(None),
                allowed_hosts: Vec::new(),
                allowed_origins: Vec::new(),
                auth: Default::default(),
                forwarding_agents: Default::default(),
                static_token_is_admin: false,
            },
            notifications_config: crate::config::NotificationsConfig::default(),
            otlp_counters: Arc::new(crate::otlp::OtlpCounters::default()),
            auth_policy: AuthPolicy::LoopbackDev,
            observability: Arc::new(crate::observability::RuntimeObservability::default()),
            observatory_config,
            observatory_stream: stream,
        };
        Self {
            state,
            pool,
            _dir: dir,
        }
    }

    fn seed_repo_and_worktree(&self, key: &str, branch: &str) -> (i64, i64) {
        let conn = self.pool.get().unwrap();
        conn.execute(
            "INSERT INTO repositories(repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
             VALUES (?1, 'devhost', '/repos/'||?1||'/.git', '/repos/'||?1, ?1, '2026-08-21T10:00:00Z', '2026-08-21T10:00:00Z')",
            [key],
        )
        .unwrap();
        let repo_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO repository_worktrees(worktree_key, repository_id, hostname, path, git_dir, branch_name, first_seen_at, last_seen_at)
             VALUES (?1||':wt', ?2, 'devhost', '/repos/'||?1, '/repos/'||?1||'/.git', ?3, '2026-08-21T10:00:00Z', '2026-08-21T10:00:00Z')",
            rusqlite::params![key, repo_id, branch],
        )
        .unwrap();
        let worktree_id = conn.last_insert_rowid();
        (repo_id, worktree_id)
    }

    fn seed_run(
        &self,
        run_key: &str,
        tool: &str,
        status: &str,
        worktree_id: Option<i64>,
        branch: Option<&str>,
        last_activity_at: &str,
    ) -> i64 {
        let conn = self.pool.get().unwrap();
        conn.execute(
            "INSERT INTO agent_runs(
                run_key, native_session_id, tool, provider_tool, hostname,
                status, status_reason, status_observed_at, started_at, last_activity_at,
                primary_worktree_id, primary_branch, event_count, error_count, freshness_json
             ) VALUES (
                ?1, ?2, ?3, ?3, 'devhost',
                ?4, 'active_signal', ?5, ?5, ?5,
                ?6, ?7, 0, 0, '{}'
             )",
            rusqlite::params![
                run_key,
                format!("sess-{run_key}"),
                tool,
                status,
                last_activity_at,
                worktree_id,
                branch,
            ],
        )
        .unwrap();
        let run_id = conn.last_insert_rowid();
        if let Some(wt_id) = worktree_id {
            conn.execute(
                "INSERT INTO agent_run_worktrees(
                    relation_key, run_id, worktree_id, evidence_kind, evidence_source,
                    trust_level, confidence, is_primary, first_seen_at, last_seen_at
                 ) VALUES (
                    ?1||':rel', ?2, ?3, 'command_cwd', 'agent-command',
                    'verified', 0.98, 1, ?4, ?4
                 )",
                rusqlite::params![run_key, run_id, wt_id, last_activity_at],
            )
            .unwrap();
        }
        run_id
    }

    fn seed_event(
        &self,
        run_id: i64,
        event_key: &str,
        kind: &str,
        observed_at: &str,
        summary: &str,
        payload_json: &str,
    ) {
        let conn = self.pool.get().unwrap();
        conn.execute(
            "INSERT INTO agent_run_events(
                event_key, run_id, observed_at, ingested_at, event_kind, source_kind, source_id,
                severity, title, summary, payload_json
             ) VALUES (
                ?1, ?2, ?3, ?3, ?4, 'logs', ?1,
                'info', '', ?5, ?6
             )",
            rusqlite::params![event_key, run_id, observed_at, kind, summary, payload_json],
        )
        .unwrap();
    }
}

fn json_keys(value: &Value) -> BTreeSet<&str> {
    value
        .as_object()
        .expect("expected JSON object")
        .keys()
        .map(String::as_str)
        .collect()
}

fn assert_invalid_input(err: anyhow::Error) {
    assert!(
        err.downcast_ref::<ServiceError>()
            .is_some_and(|service_err| matches!(service_err, ServiceError::InvalidInput(_))),
        "expected ServiceError::InvalidInput, got: {err:?}"
    );
}

fn assert_not_found(err: anyhow::Error) {
    assert!(
        err.downcast_ref::<ServiceError>()
            .is_some_and(|service_err| matches!(service_err, ServiceError::NotFound(_))),
        "expected ServiceError::NotFound, got: {err:?}"
    );
}

#[test]
fn observatory_actions_register_under_single_cortex_tool_with_exact_read_schemas() {
    let tools = tool_definitions();
    assert_eq!(tools.len(), 1, "must not add a duplicate MCP tool surface");
    assert_eq!(tools[0]["name"], "cortex");

    let names = action_names();
    let branches = tools[0]["inputSchema"]["oneOf"]
        .as_array()
        .expect("oneOf branches");

    for (action, expected_required, expected_max_limit) in [
        ("agent_runs", vec!["action"], Some(50)),
        ("agent_run", vec!["action", "run_key"], None),
        ("agent_run_events", vec!["action", "run_key"], Some(100)),
        ("repository_runs", vec!["action", "repository_id"], Some(50)),
        ("agent_observatory_status", vec!["action"], None),
    ] {
        assert!(names.contains(&action), "missing {action} in action_names");
        assert_eq!(
            required_scope_for(action),
            Some("cortex:read"),
            "{action} must require cortex:read scope"
        );
        let branch = branches
            .iter()
            .find(|b| b["properties"]["action"]["const"] == action)
            .unwrap_or_else(|| panic!("missing exact schema branch for {action}"));
        assert_eq!(
            branch["additionalProperties"], false,
            "{action} schema must deny unknown fields"
        );
        let required: Vec<&str> = branch["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(required, expected_required);
        if let Some(max_limit) = expected_max_limit {
            assert_eq!(branch["properties"]["limit"]["maximum"], max_limit);
        }
    }

    let status_branch = branches
        .iter()
        .find(|b| b["properties"]["action"]["const"] == "agent_observatory_status")
        .unwrap();
    assert_eq!(
        json_keys(&status_branch["properties"]),
        BTreeSet::from(["action"])
    );
}

#[allow(clippy::field_reassign_with_default)]
#[tokio::test]
async fn observatory_mcp_actions_match_rest_shapes_and_filters() {
    let mut cfg = AgentObservatoryConfig::default();
    cfg.enabled = true;
    cfg.stream.max_clients = 33;
    let h = TestObservatoryMcp::new(cfg);

    let (repo_a, wt_a) = h.seed_repo_and_worktree("alpha", "main");
    let (repo_b, wt_b) = h.seed_repo_and_worktree("beta", "feat/x");
    let run_a = h.seed_run(
        "run-alpha-1",
        "claude",
        "active",
        Some(wt_a),
        Some("main"),
        "2026-08-21T12:00:00Z",
    );
    let _run_b = h.seed_run(
        "run-beta-1",
        "codex",
        "completed",
        Some(wt_b),
        Some("feat/x"),
        "2026-08-21T11:00:00Z",
    );
    h.seed_event(
        run_a,
        "evt-1",
        "command",
        "2026-08-21T12:00:01Z",
        "cargo test",
        r#"{"cmd":"cargo test"}"#,
    );
    h.seed_event(
        run_a,
        "evt-2",
        "transcript",
        "2026-08-21T12:00:02Z",
        "checked output",
        r#"{"text":"ok"}"#,
    );

    // 1. agent_runs (all + filtered by single status and array status)
    let runs_all = execute_tool(&h.state, "cortex", json!({"action": "agent_runs"}), None)
        .await
        .unwrap();
    assert_eq!(
        json_keys(&runs_all),
        BTreeSet::from(["runs", "pagination", "as_of", "stream_cursor"])
    );
    assert_eq!(runs_all["runs"].as_array().unwrap().len(), 2);

    let runs_filtered = execute_tool(
        &h.state,
        "cortex",
        json!({
            "action": "agent_runs",
            "status": "active",
            "tool": ["claude"],
            "branch": "main",
            "active_only": true
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(runs_filtered["runs"].as_array().unwrap().len(), 1);
    assert_eq!(runs_filtered["runs"][0]["run_key"], "run-alpha-1");

    // 2. agent_run
    let detail = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "agent_run", "run_key": "run-alpha-1"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        json_keys(&detail),
        BTreeSet::from([
            "run",
            "actors",
            "worktree_evidence",
            "available_event_kinds",
            "commit_summary",
            "latest_stream_cursor",
        ])
    );
    assert_eq!(detail["run"]["run_key"], "run-alpha-1");

    // 3. agent_run_events (asc, kind filter, payload opt-in)
    let events_no_payload = execute_tool(
        &h.state,
        "cortex",
        json!({
            "action": "agent_run_events",
            "run_key": "run-alpha-1",
            "order": "asc"
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        json_keys(&events_no_payload),
        BTreeSet::from(["run_key", "events", "pagination", "as_of", "stream_cursor"])
    );
    assert_eq!(events_no_payload["run_key"], "run-alpha-1");
    assert_eq!(events_no_payload["events"][0]["event_key"], "evt-1");
    assert!(events_no_payload["events"][0]["payload_json"].is_null());

    let events_with_payload = execute_tool(
        &h.state,
        "cortex",
        json!({
            "action": "agent_run_events",
            "run_key": "run-alpha-1",
            "kind": "command",
            "include": "payload"
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(events_with_payload["events"].as_array().unwrap().len(), 1);
    assert_eq!(
        events_with_payload["events"][0]["payload_json"],
        r#"{"cmd":"cargo test"}"#
    );

    // 4. repository_runs (both integer and decimal-string repository_id)
    let repo_runs_int = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "repository_runs", "repository_id": repo_a}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(repo_runs_int["runs"].as_array().unwrap().len(), 1);
    assert_eq!(repo_runs_int["runs"][0]["run_key"], "run-alpha-1");

    let repo_runs_str = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "repository_runs", "repository_id": repo_b.to_string()}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(repo_runs_str["runs"].as_array().unwrap().len(), 1);
    assert_eq!(repo_runs_str["runs"][0]["run_key"], "run-beta-1");

    // 5. agent_observatory_status reflects shared StreamHub active clients
    let _subscription = h
        .state
        .observatory_stream
        .subscribe(h.state.service.clone(), None, Filter::default())
        .expect("stream slot");
    let status = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "agent_observatory_status"}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        json_keys(&status),
        BTreeSet::from([
            "enabled",
            "schema_version",
            "projection_version",
            "projector",
            "git_observer",
            "stream",
            "otlp",
            "web",
            "warnings",
        ])
    );
    assert_eq!(status["enabled"], true);
    assert_eq!(status["stream"]["active_clients"], 1);
    assert_eq!(status["stream"]["max_clients"], 33);
}

#[tokio::test]
async fn observatory_mcp_actions_reject_unknown_fields_and_invalid_arguments() {
    let h = TestObservatoryMcp::new(AgentObservatoryConfig::default());

    for bad_call in [
        json!({"action": "agent_runs", "unknown_field": 1}),
        json!({"action": "agent_run", "run_key": "rk", "extra": true}),
        json!({"action": "agent_run"}),
        json!({"action": "agent_run_events", "run_key": "rk", "bogus": "x"}),
        json!({"action": "agent_run_events"}),
        json!({"action": "repository_runs", "repository_id": 1, "extra": "nope"}),
        json!({"action": "repository_runs"}),
        json!({"action": "agent_observatory_status", "extra": true}),
        json!({"action": "agent_runs", "status": "not_a_real_status"}),
        json!({"action": "agent_runs", "limit": 0}),
        json!({"action": "agent_runs", "repository_id": 0}),
        json!({"action": "agent_runs", "repository_id": "abc"}),
        json!({"action": "agent_run_events", "run_key": "rk", "kind": "not_a_kind"}),
        json!({"action": "agent_run_events", "run_key": "rk", "order": "sideways"}),
        json!({"action": "agent_run_events", "run_key": "rk", "include": "everything"}),
        json!({"action": "agent_run_events", "run_key": "rk", "limit": 0}),
        json!({"action": "repository_runs", "repository_id": -3}),
    ] {
        let err = execute_tool(&h.state, "cortex", bad_call.clone(), None)
            .await
            .expect_err(&format!("expected InvalidInput for {bad_call}"));
        assert_invalid_input(err);
    }

    assert_not_found(
        execute_tool(
            &h.state,
            "cortex",
            json!({"action": "agent_run", "run_key": "missing-run"}),
            None,
        )
        .await
        .unwrap_err(),
    );
    assert_not_found(
        execute_tool(
            &h.state,
            "cortex",
            json!({"action": "agent_run_events", "run_key": "missing-run"}),
            None,
        )
        .await
        .unwrap_err(),
    );
    assert_not_found(
        execute_tool(
            &h.state,
            "cortex",
            json!({"action": "repository_runs", "repository_id": 99999}),
            None,
        )
        .await
        .unwrap_err(),
    );
}

#[tokio::test]
async fn observatory_mcp_actions_enforce_mcp_caps_and_report_truncation() {
    let h = TestObservatoryMcp::new(AgentObservatoryConfig::default());
    let (repo_id, wt_id) = h.seed_repo_and_worktree("capped", "main");

    let mut first_run_id = 0;
    for i in 0..55 {
        let ts = format!("2026-08-21T10:{:02}:{:02}Z", i / 60, i % 60);
        let id = h.seed_run(
            &format!("run-{i:03}"),
            "claude",
            "active",
            Some(wt_id),
            Some("main"),
            &ts,
        );
        if i == 0 {
            first_run_id = id;
        }
    }
    for i in 0..105 {
        let ts = format!("2026-08-21T11:{:02}:{:02}Z", i / 60, i % 60);
        h.seed_event(
            first_run_id,
            &format!("evt-{i:03}"),
            "command",
            &ts,
            &format!("step {i}"),
            "{}",
        );
    }

    // Requesting REST max (200) on agent_runs is capped at MCP max (50) with truncated=true.
    let first_page = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "agent_runs", "limit": 200}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(first_page["runs"].as_array().unwrap().len(), 50);
    assert_eq!(first_page["pagination"]["limit"], 50);
    assert_eq!(first_page["pagination"]["truncated"], true);
    let cursor = first_page["pagination"]["next_cursor"]
        .as_str()
        .expect("next_cursor")
        .to_string();

    let second_page = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "agent_runs", "limit": 200, "cursor": cursor}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(second_page["runs"].as_array().unwrap().len(), 5);
    assert_eq!(second_page["pagination"]["truncated"], false);
    assert!(second_page["pagination"]["next_cursor"].is_null());

    // repository_runs enforces the same 50-item MCP cap.
    let repo_page = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "repository_runs", "repository_id": repo_id, "limit": 200}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(repo_page["runs"].as_array().unwrap().len(), 50);
    assert_eq!(repo_page["pagination"]["limit"], 50);
    assert_eq!(repo_page["pagination"]["truncated"], true);

    // Requesting REST max (500) on agent_run_events is capped at MCP max (100) with truncated=true.
    let events_page_1 = execute_tool(
        &h.state,
        "cortex",
        json!({"action": "agent_run_events", "run_key": "run-000", "limit": 500}),
        None,
    )
    .await
    .unwrap();
    assert_eq!(events_page_1["events"].as_array().unwrap().len(), 100);
    assert_eq!(events_page_1["pagination"]["limit"], 100);
    assert_eq!(events_page_1["pagination"]["truncated"], true);
    let event_cursor = events_page_1["pagination"]["next_cursor"]
        .as_str()
        .expect("event next_cursor")
        .to_string();

    let events_page_2 = execute_tool(
        &h.state,
        "cortex",
        json!({
            "action": "agent_run_events",
            "run_key": "run-000",
            "limit": 500,
            "cursor": event_cursor
        }),
        None,
    )
    .await
    .unwrap();
    assert_eq!(events_page_2["events"].as_array().unwrap().len(), 5);
    assert_eq!(events_page_2["pagination"]["truncated"], false);
    assert!(events_page_2["pagination"]["next_cursor"].is_null());
}
