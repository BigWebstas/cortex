//! AO-104: Bounded concurrency, load, and failure-injection tests for the Agent
//! Observatory projector, Git watcher/discovery, SSE stream hub, cancellation,
//! and shutdown.
//!
//! Run in normal CI:
//!   `cargo test --test observatory_load_failure`
//!
//! Emit the archived proof JSON:
//!   `CORTEX_AO104_REPORT_PATH=docs/plans/agent-observatory/proof/ao-104-load-proof.json \
//!     cargo test --test observatory_load_failure ao104_emit_proof_report -- --nocapture`

use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cortex::agent_observatory::stream::{Filter, StreamHub};
use cortex::app::AgentRunQuery;
use cortex::config::{
    AgentObservatoryConfig, AgentObservatoryGitConfig, AgentObservatoryStreamConfig, Config,
    StorageConfig,
};
use cortex::git_observer::discovery::{
    DiscoveryOptions, DiscoveryWarningKind, discover_repositories,
};
use cortex::git_observer::watcher::{
    GitWatchAction, GitWatchEvent, GitWatchEventKind, GitWatchQueueOptions, WatchEnqueueResult,
    WatchPlan, WatchTarget, git_watch_channel,
};
use cortex::runtime::RuntimeCore;
use rusqlite::{Connection, params};
use serde::Serialize;

const SSE_MAX_CLIENTS: usize = 256;
const SSE_BURST_EVENTS: usize = 60;
const PROJECTOR_BURST_RUNS: usize = 12;
const PROJECTOR_EVENTS_PER_RUN: usize = 10;

#[derive(Debug, Serialize)]
struct Ao104ProofReport {
    schema: u32,
    sse_256_clients: Sse256Proof,
    sse_slow_client: SseSlowClientProof,
    git_watcher_overflow: GitWatcherProof,
    projector_busy_and_shutdown: ProjectorBusyProof,
}

#[derive(Debug, Serialize)]
struct Sse256Proof {
    max_clients: usize,
    concurrent_clients: usize,
    overflow_client_rejected: bool,
    events_per_client: usize,
    total_frames_delivered: usize,
    active_clients_after_drop: usize,
    elapsed_ms: u128,
}

#[derive(Debug, Serialize)]
struct SseSlowClientProof {
    fast_client_frames: usize,
    slow_client_reset_event: String,
    slow_client_reset_reason: String,
    slow_client_closed_after_reset: bool,
    active_clients_after_drop: usize,
}

#[derive(Debug, Serialize)]
struct GitWatcherProof {
    channel_capacity: usize,
    burst_events_sent: usize,
    queued_count: usize,
    overflow_signaled_count: usize,
    channel_overflow_actions: Vec<String>,
    pending_cap_overflow_actions: Vec<String>,
    pending_repositories_after_reconcile: usize,
    discovered_repositories: usize,
    discovery_limit: usize,
    discovery_limit_warning_emitted: bool,
}

#[derive(Debug, Serialize)]
struct ProjectorBusyProof {
    burst_logs_inserted: usize,
    expected_runs: usize,
    projected_runs: usize,
    projected_events: usize,
    busy_error_classified_retry_safe: bool,
    reads_succeeded_while_locked: bool,
    projector_health_status: String,
    maintenance_shutdown_clean: bool,
    runtime_shutdown_clean: bool,
    shutdown_elapsed_ms: u128,
    total_elapsed_ms: u128,
}

#[allow(clippy::field_reassign_with_default)]
fn test_config(db_path: &Path, git_root: Option<&Path>) -> Config {
    let mut config = Config::default();
    config.storage = StorageConfig {
        db_path: db_path.to_path_buf(),
        pool_size: 4,
        max_db_size_mb: 0,
        recovery_db_size_mb: 0,
        min_free_disk_mb: 0,
        recovery_free_disk_mb: 0,
        ..StorageConfig::default()
    };
    config.agent_observatory = AgentObservatoryConfig {
        enabled: true,
        projector_poll_ms: 40,
        projector_page_rows: 25,
        projector_page_bytes: 1_048_576,
        git: AgentObservatoryGitConfig {
            enabled: git_root.is_some(),
            roots: git_root
                .map(|path| vec![path.to_string_lossy().into_owned()])
                .unwrap_or_default(),
            reconcile_interval_secs: 60,
            ..AgentObservatoryGitConfig::default()
        },
        ..AgentObservatoryConfig::default()
    };
    config
}

fn seed_outbox_events(db_path: &Path, count: usize) {
    let conn = Connection::open(db_path).expect("open sqlite for outbox seed");
    conn.pragma_update(None, "foreign_keys", "ON")
        .expect("enable foreign_keys");
    let now = chrono::Utc::now();
    let created = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let expires =
        (now + chrono::Duration::hours(1)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    conn.execute(
        "INSERT INTO agent_runs (
            run_key, native_session_id, tool, hostname, status, status_reason,
            status_observed_at, started_at, last_activity_at, event_count,
            freshness_json, metadata_json
         ) VALUES (?1, 'ao104-sess-stream', 'claude', 'ao104-host', 'active', 'stream_test',
                   ?2, ?2, ?2, 0, '{}', '{}')",
        params!["run:ao104-stream", created],
    )
    .expect("insert agent_runs row");
    let run_id: i64 = conn
        .query_row(
            "SELECT id FROM agent_runs WHERE run_key = 'run:ao104-stream'",
            [],
            |row| row.get(0),
        )
        .expect("load run_id");

    let tx = conn.unchecked_transaction().expect("begin seed tx");
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO agent_stream_outbox (
                    outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at
                 ) VALUES (?1, ?2, 'run.updated', ?3, ?4, ?5)",
            )
            .expect("prepare outbox insert");
        for idx in 1..=count {
            stmt.execute(params![
                format!("ao104-evt-{idx:04}"),
                run_id,
                expires,
                format!(r#"{{"seq":{idx},"phase":"ao104"}}"#),
                created,
            ])
            .expect("insert outbox row");
        }
    }
    tx.commit().expect("commit outbox seed");
}

async fn wait_for_zero_clients(hub: &StreamHub) -> usize {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while hub.status().active_clients > 0 && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    hub.status().active_clients
}

async fn run_sse_256_scenario() -> Sse256Proof {
    let started = Instant::now();
    let temp = tempfile::tempdir().expect("tempdir");
    let db_path = temp.path().join("ao104-sse-256.db");
    let runtime = RuntimeCore::query_only(test_config(&db_path, None))
        .await
        .expect("query_only runtime");
    seed_outbox_events(&db_path, SSE_BURST_EVENTS);

    let hub = StreamHub::new(&AgentObservatoryStreamConfig {
        max_clients: SSE_MAX_CLIENTS,
        client_queue: 16,
        replay_limit: 500,
        outbox_retention_secs: 3600,
        max_event_bytes: 16_384,
        keepalive_secs: 15,
    });

    let mut subs = Vec::with_capacity(SSE_MAX_CLIENTS);
    for _ in 0..SSE_MAX_CLIENTS {
        let sub = hub
            .subscribe(runtime.service(), Some(0), Filter::default())
            .expect("within max_clients cap");
        subs.push(sub);
    }
    assert_eq!(hub.status().active_clients, SSE_MAX_CLIENTS);

    // 257th client must be rejected immediately without queuing or panicking.
    let overflow_rejected = hub
        .subscribe(runtime.service(), Some(0), Filter::default())
        .is_none();
    assert!(overflow_rejected, "client #257 must be rejected by cap");

    let mut tasks = Vec::with_capacity(SSE_MAX_CLIENTS);
    for (client_idx, mut sub) in subs.into_iter().enumerate() {
        tasks.push(tokio::spawn(async move {
            let mut received = Vec::with_capacity(SSE_BURST_EVENTS);
            for expected_id in 1..=SSE_BURST_EVENTS {
                let frame = tokio::time::timeout(Duration::from_secs(10), sub.next())
                    .await
                    .unwrap_or_else(|_| {
                        panic!("client {client_idx} timed out on frame {expected_id}")
                    })
                    .unwrap_or_else(|| {
                        panic!("client {client_idx} closed early on frame {expected_id}")
                    });
                assert_eq!(
                    frame.id,
                    expected_id.to_string(),
                    "client {client_idx} out-of-order/missing frame"
                );
                assert_eq!(frame.event, "run.updated");
                received.push(frame.id);
            }
            drop(sub);
            received.len()
        }));
    }

    let mut total_frames = 0usize;
    for task in tasks {
        let count = task.await.expect("client task panicked");
        assert_eq!(count, SSE_BURST_EVENTS);
        total_frames += count;
    }

    let active_after_drop = wait_for_zero_clients(&hub).await;
    assert_eq!(
        active_after_drop, 0,
        "all 256 SSE client permits must return to baseline 0"
    );

    Sse256Proof {
        max_clients: SSE_MAX_CLIENTS,
        concurrent_clients: SSE_MAX_CLIENTS,
        overflow_client_rejected: overflow_rejected,
        events_per_client: SSE_BURST_EVENTS,
        total_frames_delivered: total_frames,
        active_clients_after_drop: active_after_drop,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

async fn run_sse_slow_client_scenario_paused() -> SseSlowClientProof {
    let temp = tempfile::tempdir().expect("tempdir");
    let db_path = temp.path().join("ao104-sse-slow.db");
    let runtime = RuntimeCore::query_only(test_config(&db_path, None))
        .await
        .expect("query_only runtime");
    seed_outbox_events(&db_path, 10);

    let hub = StreamHub::new(&AgentObservatoryStreamConfig {
        max_clients: 8,
        client_queue: 2,
        replay_limit: 50,
        outbox_retention_secs: 3600,
        max_event_bytes: 16_384,
        keepalive_secs: 15,
    });

    let mut slow = hub
        .subscribe(runtime.service(), Some(0), Filter::default())
        .expect("subscribe slow client");
    let mut fast = hub
        .subscribe(runtime.service(), Some(0), Filter::default())
        .expect("subscribe fast client");
    assert_eq!(hub.status().active_clients, 2);

    // Fast client receives all 10 events cleanly while slow client never reads.
    let mut fast_frames = 0usize;
    for expected in 1..=10 {
        let frame = fast.next().await.expect("fast frame");
        assert_eq!(frame.id, expected.to_string());
        assert_eq!(frame.event, "run.updated");
        fast_frames += 1;
    }

    // Let slow client's producer fill its 2-slot queue and park on LAG_TIMEOUT.
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    tokio::time::advance(Duration::from_secs(31)).await;
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }

    let reset_frame = slow.next().await.expect("slow client reset frame");
    assert_eq!(reset_frame.event, "observatory.reset");
    let parsed: serde_json::Value =
        serde_json::from_str(&reset_frame.data).expect("valid reset json");
    let reason = parsed["data"]["reason"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert_eq!(reason, "subscriber_lagged");

    let closed_after_reset = slow.next().await.is_none();
    assert!(closed_after_reset, "slow stream must end after reset frame");

    drop(slow);
    drop(fast);
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    let active_after_drop = hub.status().active_clients;
    assert_eq!(active_after_drop, 0);

    SseSlowClientProof {
        fast_client_frames: fast_frames,
        slow_client_reset_event: reset_frame.event,
        slow_client_reset_reason: reason,
        slow_client_closed_after_reset: closed_after_reset,
        active_clients_after_drop: active_after_drop,
    }
}

fn run_git_watcher_overflow_scenario() -> GitWatcherProof {
    let temp = tempfile::tempdir().expect("tempdir");
    let canonical_root = std::fs::canonicalize(temp.path()).expect("canonicalize tempdir");

    // 1. Build a canonical watch plan with 8 repositories.
    let mut targets = Vec::new();
    for idx in 0..8 {
        let repo_dir = canonical_root.join(format!("repo-{idx:02}"));
        std::fs::create_dir_all(repo_dir.join(".git")).expect("create fake repo");
        targets.push(WatchTarget {
            path: repo_dir.join(".git"),
            repository_keys: vec![format!("repo:{idx:02}")],
            discovers_repositories: false,
        });
    }
    // Add 4 more fake repositories to test discovery limit = 5 over 12 total repos.
    for idx in 8..12 {
        let repo_dir = canonical_root.join(format!("repo-{idx:02}"));
        std::fs::create_dir_all(repo_dir.join(".git")).expect("create extra fake repo");
    }

    let plan = WatchPlan { targets };
    let options = GitWatchQueueOptions {
        channel_capacity: 8,
        max_pending_repositories: 4,
        debounce: Duration::from_millis(500),
    };
    let (sender, mut queue) = git_watch_channel(&plan, options).expect("create git watch channel");

    let t0 = Instant::now();
    let burst_events_sent = 256usize;
    let mut queued_count = 0usize;
    let mut overflow_signaled_count = 0usize;
    for idx in 0..burst_events_sent {
        let repo_idx = idx % 8;
        let event = GitWatchEvent {
            kind: GitWatchEventKind::Change,
            paths: vec![canonical_root.join(format!("repo-{repo_idx:02}/.git/HEAD"))],
            observed_at: t0,
        };
        match sender.try_send(event) {
            WatchEnqueueResult::Queued => queued_count += 1,
            WatchEnqueueResult::OverflowSignaled => overflow_signaled_count += 1,
            WatchEnqueueResult::Closed => panic!("watch channel closed unexpectedly"),
        }
    }
    assert_eq!(queued_count, options.channel_capacity);
    assert_eq!(
        overflow_signaled_count,
        burst_events_sent - options.channel_capacity
    );

    let channel_overflow_actions = queue.poll(t0 + Duration::from_secs(1));
    assert_eq!(
        channel_overflow_actions,
        vec![GitWatchAction::FullReconcile]
    );
    assert_eq!(queue.pending_repository_count(), 0);

    // 2. Pending-repository map overflow (5 distinct repos > max_pending_repositories = 4)
    //    within channel_capacity = 8 must also coalesce cleanly to FullReconcile.
    let t1 = t0 + Duration::from_secs(2);
    for repo_idx in 0..5 {
        let res = sender.try_send(GitWatchEvent {
            kind: GitWatchEventKind::Change,
            paths: vec![canonical_root.join(format!("repo-{repo_idx:02}/.git/HEAD"))],
            observed_at: t1,
        });
        assert_eq!(res, WatchEnqueueResult::Queued);
    }
    let pending_cap_actions = queue.poll(t1 + Duration::from_secs(1));
    assert_eq!(pending_cap_actions, vec![GitWatchAction::FullReconcile]);
    assert_eq!(queue.pending_repository_count(), 0);

    // 3. Bounded repository discovery stops at max_repositories = 5 and emits warning.
    let discovery_limit = 5usize;
    let discovery = discover_repositories(
        &[canonical_root],
        DiscoveryOptions {
            max_depth: 3,
            max_repositories: discovery_limit,
        },
    );
    assert_eq!(discovery.repositories.len(), discovery_limit);
    let limit_warning_emitted = discovery.warnings.iter().any(|warning| {
        matches!(
            warning.kind,
            DiscoveryWarningKind::RepositoryLimitReached { limit } if limit == discovery_limit
        )
    });
    assert!(
        limit_warning_emitted,
        "expected RepositoryLimitReached warning"
    );

    GitWatcherProof {
        channel_capacity: options.channel_capacity,
        burst_events_sent,
        queued_count,
        overflow_signaled_count,
        channel_overflow_actions: channel_overflow_actions
            .iter()
            .map(|a| format!("{a:?}"))
            .collect(),
        pending_cap_overflow_actions: pending_cap_actions
            .iter()
            .map(|a| format!("{a:?}"))
            .collect(),
        pending_repositories_after_reconcile: queue.pending_repository_count(),
        discovered_repositories: discovery.repositories.len(),
        discovery_limit,
        discovery_limit_warning_emitted: limit_warning_emitted,
    }
}

fn seed_ai_log_burst(db_path: &Path, runs: usize, events_per_run: usize) -> i64 {
    let conn = Connection::open(db_path).expect("open sqlite for log burst");
    let now = chrono::Utc::now();
    let tx = conn.unchecked_transaction().expect("begin burst tx");
    {
        let mut stmt = tx
            .prepare(
                "INSERT INTO logs (
                    timestamp, received_at, source_ip, hostname, facility, app_name,
                    severity, message, raw, ai_tool, ai_project, ai_session_id,
                    ai_transcript_path, metadata_json
                 ) VALUES (?1, ?2, '127.0.0.1', 'ao104-node', 'daemon', 'claude', 'info', ?3, ?3,
                           'claude', '/workspace/ao104', ?4, ?5, '{}')",
            )
            .expect("prepare log burst insert");
        for run_idx in 0..runs {
            let session_id = format!("ao104-sess-{run_idx:03}");
            let transcript_path = format!("/home/tester/.claude/projects/ao104/{session_id}.jsonl");
            for evt_idx in 0..events_per_run {
                let ts = (now + chrono::Duration::milliseconds((run_idx * 100 + evt_idx) as i64))
                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
                stmt.execute(params![
                    ts,
                    ts,
                    format!("assistant response #{evt_idx} for {session_id}"),
                    session_id,
                    transcript_path,
                ])
                .expect("insert burst log");
            }
        }
    }
    tx.commit().expect("commit burst logs");
    conn.query_row("SELECT MAX(id) FROM logs", [], |row| row.get(0))
        .expect("load max log id")
}

async fn run_projector_busy_and_shutdown_scenario() -> ProjectorBusyProof {
    let started = Instant::now();
    let temp = tempfile::tempdir().expect("tempdir");
    let db_path = temp.path().join("ao104-projector.db");
    let git_root = temp.path().join("repos");
    std::fs::create_dir_all(&git_root).expect("create git root");

    let runtime = RuntimeCore::for_server(test_config(&db_path, Some(&git_root)))
        .await
        .expect("server runtime");

    let total_burst = PROJECTOR_BURST_RUNS * PROJECTOR_EVENTS_PER_RUN;
    let max_log_id = seed_ai_log_burst(&db_path, PROJECTOR_BURST_RUNS, PROJECTOR_EVENTS_PER_RUN);

    // Lower busy_timeout on every pooled connection so write-lock contention
    // surfaces deterministically as SQLITE_BUSY without multi-second sleeps.
    {
        let mut conns = Vec::new();
        for _ in 0..4 {
            let conn = runtime.pool().get().expect("checkout pooled conn");
            conn.pragma_update(None, "busy_timeout", 50_i64)
                .expect("set fast busy_timeout");
            conns.push(conn);
        }
    }

    // Hold an external BEGIN IMMEDIATE write lock synchronized by channels.
    let (locked_tx, locked_rx) = mpsc::channel::<()>();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let lock_db_path = db_path.clone();
    let lock_thread = std::thread::spawn(move || {
        let conn = Connection::open(&lock_db_path).expect("open locker conn");
        conn.execute_batch("BEGIN IMMEDIATE;")
            .expect("acquire write lock");
        locked_tx.send(()).expect("signal lock acquired");
        release_rx.recv().expect("wait for release signal");
        conn.execute_batch("ROLLBACK;").expect("release write lock");
    });
    locked_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("locker thread acquired BEGIN IMMEDIATE");

    // 1. Prove the external BEGIN IMMEDIATE genuinely triggers SQLITE_BUSY on competing writers.
    let probe_conn = Connection::open(&db_path).expect("open probe conn");
    probe_conn
        .pragma_update(None, "busy_timeout", 20_i64)
        .expect("set probe busy_timeout");
    let busy_probe = probe_conn.execute_batch("BEGIN IMMEDIATE;");
    let busy_retry_safe = matches!(
        busy_probe,
        Err(rusqlite::Error::SqliteFailure(err, _))
            if err.code == rusqlite::ErrorCode::DatabaseBusy
                || err.code == rusqlite::ErrorCode::DatabaseLocked
    );
    assert!(
        busy_retry_safe,
        "expected SQLITE_BUSY/SQLITE_LOCKED under held BEGIN IMMEDIATE, got: {busy_probe:?}"
    );
    drop(probe_conn);

    // 2. Start live maintenance (projector + Git reconciler) WHILE write lock is held.
    let maintenance = runtime.spawn_maintenance_tasks();

    // 3. Prove concurrent WAL reads remain unblocked under active write contention,
    //    and wait briefly so the live projector actually collides with the held lock.
    let read_while_locked = runtime
        .service()
        .observatory_runs(AgentRunQuery::default(), None, 25)
        .await;
    let reads_succeeded_while_locked = read_while_locked.is_ok();
    assert!(
        reads_succeeded_while_locked,
        "WAL read queries must not block during write lock"
    );
    // Allow at least one 50ms busy_timeout cycle so the projector genuinely experiences SQLITE_BUSY.
    tokio::time::sleep(Duration::from_millis(120)).await;

    // 4. Release external write lock and assert the live projector recovers and drains all 120 rows.
    release_tx.send(()).expect("signal write lock release");
    lock_thread.join().expect("join locker thread");

    // Restore normal busy_timeout so background maintenance operates cleanly.
    {
        let mut conns = Vec::new();
        for _ in 0..4 {
            if let Ok(conn) = runtime.pool().get() {
                let _ = conn.pragma_update(None, "busy_timeout", 5000_i64);
                conns.push(conn);
            }
        }
    }

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let (mut projected_runs, mut projected_events, mut log_cursor) = (0usize, 0usize, 0i64);
    while tokio::time::Instant::now() < deadline {
        let conn = runtime.pool().get().expect("pool get");
        projected_runs = conn
            .query_row("SELECT COUNT(*) FROM agent_runs", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count runs") as usize;
        projected_events = conn
            .query_row("SELECT COUNT(*) FROM agent_run_events", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count events") as usize;
        let cursor_str: String = conn
            .query_row(
                "SELECT cursor_value FROM agent_projection_cursors
                 WHERE cursor_type = 'source' AND source_name = 'logs'",
                [],
                |row| row.get(0),
            )
            .unwrap_or_default();
        log_cursor = cursor_str.parse::<i64>().unwrap_or(0);
        drop(conn);

        if projected_runs == PROJECTOR_BURST_RUNS
            && projected_events == total_burst
            && log_cursor >= max_log_id
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert_eq!(
        projected_runs, PROJECTOR_BURST_RUNS,
        "projector must recover from SQLITE_BUSY and project all burst runs"
    );
    assert_eq!(
        projected_events, total_burst,
        "projector must project every burst event with zero loss or duplicates"
    );
    assert_eq!(
        log_cursor, max_log_id,
        "logs projection cursor must advance to max burst log id"
    );

    let projector_health_status: String = {
        let conn = runtime.pool().get().expect("pool get health");
        conn.query_row(
            "SELECT COALESCE(json_extract(cursor_value, '$.status'), 'unknown')
             FROM agent_projection_cursors
             WHERE cursor_type = 'health' AND source_name = 'projector'",
            [],
            |row| row.get(0),
        )
        .unwrap_or_else(|_| "unknown".to_string())
    };
    assert_eq!(projector_health_status, "ok");

    // 5. Bounded cooperative cancellation and shutdown of maintenance + runtime.
    let shutdown_started = Instant::now();
    let maintenance_shutdown_clean = maintenance.shutdown(Duration::from_secs(5)).await;
    let runtime_shutdown_clean = runtime.shutdown(Duration::from_secs(5)).await;
    let shutdown_elapsed_ms = shutdown_started.elapsed().as_millis();

    assert!(
        maintenance_shutdown_clean,
        "maintenance tasks must shut down cleanly within timeout"
    );
    assert!(
        runtime_shutdown_clean,
        "runtime core must shut down cleanly within timeout"
    );
    assert!(
        shutdown_elapsed_ms < 5_000,
        "shutdown took {shutdown_elapsed_ms}ms, exceeding 5000ms budget"
    );

    ProjectorBusyProof {
        burst_logs_inserted: total_burst,
        expected_runs: PROJECTOR_BURST_RUNS,
        projected_runs,
        projected_events,
        busy_error_classified_retry_safe: busy_retry_safe,
        reads_succeeded_while_locked,
        projector_health_status,
        maintenance_shutdown_clean,
        runtime_shutdown_clean,
        shutdown_elapsed_ms,
        total_elapsed_ms: started.elapsed().as_millis(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ao104_sse_256_concurrent_clients_cap_and_fast_burst_delivery() {
    let proof = run_sse_256_scenario().await;
    assert_eq!(
        proof.total_frames_delivered,
        SSE_MAX_CLIENTS * SSE_BURST_EVENTS
    );
}

#[tokio::test(start_paused = true)]
async fn ao104_sse_slow_client_lag_reset_does_not_block_fast_client() {
    let proof = run_sse_slow_client_scenario_paused().await;
    assert_eq!(proof.slow_client_reset_reason, "subscriber_lagged");
}

#[test]
fn ao104_git_watcher_overflow_coalesces_to_full_reconcile_and_bounds_discovery() {
    let proof = run_git_watcher_overflow_scenario();
    assert_eq!(proof.channel_overflow_actions, vec!["FullReconcile"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ao104_projector_burst_sqlite_busy_recovery_and_bounded_shutdown() {
    let proof = run_projector_busy_and_shutdown_scenario().await;
    assert!(proof.maintenance_shutdown_clean && proof.runtime_shutdown_clean);
}

#[test]
fn ao104_emit_proof_report() {
    let multi_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("build multi_thread rt");
    let sse_256 = multi_rt.block_on(run_sse_256_scenario());
    let projector = multi_rt.block_on(run_projector_busy_and_shutdown_scenario());
    drop(multi_rt);

    let paused_rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .expect("build paused rt");
    let sse_slow = paused_rt.block_on(run_sse_slow_client_scenario_paused());
    drop(paused_rt);

    let git_watcher = run_git_watcher_overflow_scenario();

    let report = Ao104ProofReport {
        schema: 1,
        sse_256_clients: sse_256,
        sse_slow_client: sse_slow,
        git_watcher_overflow: git_watcher,
        projector_busy_and_shutdown: projector,
    };

    let json = serde_json::to_string_pretty(&report).expect("serialize ao104 proof");
    if let Ok(path) = std::env::var("CORTEX_AO104_REPORT_PATH") {
        let path = Path::new(&path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create report parent dir");
        }
        std::fs::write(path, format!("{json}\n")).expect("write ao104 proof report");
        eprintln!("AO-104 proof written to {}", path.display());
    }
}
