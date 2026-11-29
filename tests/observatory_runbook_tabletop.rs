//! AO-109: Tabletop execution proof for `docs/runbooks/agent-observatory.md`
//! starting from the synthetic schema-43 fixture (`tests/fixtures/schema-43.sql`)
//! through schema upgrade, feature enablement, backfill/projection, WAL-safe
//! backup, non-destructive disable/rollback, clean-handle restore, and
//! integrity verification.
//!
//! Run and emit JSON proof:
//!   `CORTEX_AO109_REPORT_PATH=docs/plans/agent-observatory/proof/ao-109-runbook-tabletop.json \
//!     cargo test --test observatory_runbook_tabletop --locked -- --nocapture`

use std::path::Path;
use std::time::Duration;

use cortex::agent_observatory::stream::StreamHub;
use cortex::app::AgentRunQuery;
use cortex::config::{AgentObservatoryConfig, Config, StorageConfig};
use cortex::runtime::RuntimeCore;
use rusqlite::{Connection, params};
use serde::Serialize;

const SCHEMA_43_SQL: &str = include_str!("fixtures/schema-43.sql");

#[derive(Debug, Serialize)]
struct RunbookTabletopProof {
    schema: u32,
    starting_schema_version: i64,
    upgraded_schema_version: i64,
    legacy_log_preserved: bool,
    projected_runs: usize,
    projected_events: usize,
    live_overwrite_refused: bool,
    disable_rollback_enabled_flag: bool,
    disable_rollback_preserved_runs: usize,
    restored_integrity_ok: bool,
    restored_foreign_key_violations: usize,
    restored_logs_count: usize,
    restored_runs_count: usize,
    restored_events_count: usize,
}

#[allow(clippy::field_reassign_with_default)]
fn config_for(db_path: &Path, observatory_enabled: bool) -> Config {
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
        enabled: observatory_enabled,
        projector_poll_ms: 500,
        projector_page_rows: 50,
        projector_page_bytes: 1_048_576,
        ..AgentObservatoryConfig::default()
    };
    config
}

fn check_sqlite_integrity(db_path: &Path) -> (bool, usize) {
    let conn = Connection::open(db_path).expect("open sqlite for integrity check");
    let integrity: Vec<String> = conn
        .prepare("PRAGMA integrity_check;")
        .expect("prepare integrity_check")
        .query_map([], |row| row.get(0))
        .expect("run integrity_check")
        .collect::<Result<Vec<_>, _>>()
        .expect("collect integrity_check");
    let fk_violations: usize = conn
        .prepare("PRAGMA foreign_key_check;")
        .expect("prepare foreign_key_check")
        .query_map([], |row| row.get::<_, String>(0))
        .expect("run foreign_key_check")
        .count();
    (integrity == vec!["ok".to_string()], fk_violations)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ao109_runbook_tabletop_schema43_upgrade_backfill_disable_and_restore() {
    let temp = tempfile::tempdir().expect("tempdir");
    let live_db = temp.path().join("cortex-live.db");
    let backup_db = temp.path().join("cortex-backup.db");
    let restored_db = temp.path().join("cortex-restored.db");

    // 1. Seed temp schema-43 fixture (Runbook Section 1 baseline) plus the
    //    pre-43 maintenance_jobs table (Migration 26) expected by RuntimeCore startup.
    let starting_schema_version: i64 = {
        let conn = Connection::open(&live_db).expect("create schema-43 db");
        conn.execute_batch(SCHEMA_43_SQL)
            .expect("apply schema-43.sql");
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS maintenance_jobs (
                 id          INTEGER PRIMARY KEY AUTOINCREMENT,
                 kind        TEXT NOT NULL,
                 status      TEXT NOT NULL,
                 started_at  TEXT NOT NULL,
                 finished_at TEXT,
                 result_json TEXT
             );
             CREATE INDEX IF NOT EXISTS idx_maintenance_jobs_kind_status
                 ON maintenance_jobs(kind, status);
             CREATE TABLE IF NOT EXISTS ai_skill_events (
                 id            INTEGER PRIMARY KEY AUTOINCREMENT,
                 log_id        INTEGER NOT NULL REFERENCES logs(id) ON DELETE CASCADE,
                 ai_tool       TEXT NOT NULL,
                 ai_project    TEXT,
                 ai_session_id TEXT,
                 hostname      TEXT NOT NULL,
                 timestamp     TEXT NOT NULL,
                 skill_name    TEXT NOT NULL,
                 skill_plugin  TEXT,
                 event_kind    TEXT NOT NULL,
                 evidence_kind TEXT NOT NULL,
                 created_at    TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
                 UNIQUE(log_id, skill_name, event_kind, evidence_kind)
             );
             CREATE TABLE IF NOT EXISTS ai_mcp_events (
                 id             INTEGER PRIMARY KEY AUTOINCREMENT,
                 call_log_id    INTEGER REFERENCES logs(id) ON DELETE CASCADE,
                 result_log_id  INTEGER REFERENCES logs(id) ON DELETE SET NULL,
                 ai_tool        TEXT NOT NULL,
                 ai_project     TEXT,
                 ai_session_id  TEXT,
                 hostname       TEXT NOT NULL,
                 timestamp      TEXT NOT NULL,
                 turn_id        TEXT,
                 call_id        TEXT NOT NULL,
                 tool_name      TEXT NOT NULL,
                 mcp_server     TEXT,
                 mcp_tool       TEXT,
                 event_kind     TEXT NOT NULL,
                 status         TEXT,
                 duration_ms    INTEGER,
                 is_error       INTEGER,
                 arguments_json TEXT,
                 output_preview TEXT,
                 error_text     TEXT,
                 metadata_json  TEXT,
                 created_at     TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
             );
             CREATE TABLE IF NOT EXISTS ai_hook_events (
                 id                    INTEGER PRIMARY KEY AUTOINCREMENT,
                 log_id                INTEGER REFERENCES logs(id) ON DELETE SET NULL,
                 ai_tool               TEXT NOT NULL,
                 ai_project            TEXT,
                 ai_session_id         TEXT,
                 hostname              TEXT NOT NULL,
                 timestamp             TEXT NOT NULL,
                 hook_event            TEXT NOT NULL,
                 hook_name             TEXT,
                 hook_source           TEXT,
                 hook_command          TEXT,
                 status                TEXT NOT NULL,
                 exit_code             INTEGER,
                 duration_ms           INTEGER,
                 stdout_preview        TEXT,
                 stderr_preview        TEXT,
                 persisted_output_path TEXT,
                 trusted_hash          TEXT,
                 evidence_kind         TEXT NOT NULL,
                 metadata_json         TEXT,
                 created_at            TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
             );",
        )
        .expect("ensure pre-43 operational/AI tables");
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("read schema-43 max version")
    };
    assert_eq!(starting_schema_version, 43);

    // 2. Upgrade + enable Agent Observatory (Runbook Sections 2 & 3).
    let runtime = RuntimeCore::for_server(config_for(&live_db, true))
        .await
        .expect("upgrade schema-43 and start runtime");

    let (upgraded_schema_version, legacy_log_preserved): (i64, bool) = {
        let conn = runtime.pool().get().expect("pool get");
        let max_ver: i64 = conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
                row.get(0)
            })
            .expect("read upgraded schema version");
        let legacy_msg: String = conn
            .query_row("SELECT message FROM logs WHERE id = 1", [], |row| {
                row.get(0)
            })
            .expect("read legacy log id=1");
        (max_ver, legacy_msg == "synthetic legacy log")
    };
    assert!(upgraded_schema_version >= 54);
    assert!(legacy_log_preserved);

    // 3. Seed canonical AI transcripts & run projector backfill (Runbook Section 4).
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    {
        let conn = runtime.pool().get().expect("pool get seed");
        for idx in 1..=6 {
            let group = (idx + 1) / 2;
            let tool = if group % 2 == 0 { "codex" } else { "claude" };
            let sess = format!("ao109-session-{group}");
            conn.execute(
                "INSERT INTO logs (
                    timestamp, received_at, source_ip, hostname, facility, app_name,
                    severity, message, raw, ai_tool, ai_project, ai_session_id,
                    ai_transcript_path, metadata_json
                 ) VALUES (?1, ?1, '127.0.0.1', 'runbook-host', 'daemon', ?2, 'info', ?3, ?3,
                           ?2, '/workspace/runbook', ?4, ?5, '{}')",
                params![
                    now,
                    tool,
                    format!("runbook turn #{idx}"),
                    sess,
                    format!("/home/ops/.claude/projects/runbook/{sess}.jsonl"),
                ],
            )
            .expect("insert canonical AI transcript log");
        }
    }

    let maintenance = runtime.spawn_maintenance_tasks();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let (mut projected_runs, mut projected_events) = (0usize, 0usize);
    while tokio::time::Instant::now() < deadline {
        let conn = runtime.pool().get().expect("pool get counts");
        projected_runs = conn
            .query_row("SELECT COUNT(*) FROM agent_runs", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count agent_runs") as usize;
        projected_events = conn
            .query_row("SELECT COUNT(*) FROM agent_run_events", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count agent_run_events") as usize;
        drop(conn);
        if projected_runs == 3 && projected_events == 6 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(projected_runs, 3);
    assert_eq!(projected_events, 6);

    // 4. WAL-safe online backup & live-overwrite refusal (Runbook Sections 1 & 8).
    let live_overwrite_refused = runtime
        .service()
        .db_backup(Some(live_db.clone()))
        .await
        .is_err();
    assert!(
        live_overwrite_refused,
        "backup must refuse overwriting the live DB path"
    );
    runtime
        .service()
        .db_backup(Some(backup_db.clone()))
        .await
        .expect("online WAL-safe backup");

    assert!(maintenance.shutdown(Duration::from_secs(5)).await);
    assert!(runtime.shutdown(Duration::from_secs(5)).await);

    // 5. Non-destructive disable / rollback (Runbook Section 7).
    let disabled_cfg = config_for(&live_db, false);
    let disabled_runtime = RuntimeCore::for_server(disabled_cfg.clone())
        .await
        .expect("restart with agent_observatory.enabled = false");
    let stream_status = StreamHub::new(&disabled_cfg.agent_observatory.stream).status();
    let status = disabled_runtime
        .service()
        .observatory_status(&disabled_cfg.agent_observatory, stream_status)
        .await
        .expect("observatory_status while disabled");
    let disable_rollback_enabled_flag = status.enabled;
    assert!(!disable_rollback_enabled_flag);
    let disable_rollback_preserved_runs = disabled_runtime
        .service()
        .observatory_runs(AgentRunQuery::default(), None, 25)
        .await
        .expect("list runs while disabled")
        .items
        .len();
    assert_eq!(disable_rollback_preserved_runs, 3);
    assert!(disabled_runtime.shutdown(Duration::from_secs(5)).await);

    // 6. Clean-handle restore onto fresh path without stale WAL/SHM sidecars (Runbook Section 8).
    std::fs::copy(&backup_db, &restored_db).expect("copy verified backup to restore path");
    let (restored_integrity_ok, restored_foreign_key_violations) =
        check_sqlite_integrity(&restored_db);
    assert!(restored_integrity_ok);
    assert_eq!(restored_foreign_key_violations, 0);

    let restored_runtime = RuntimeCore::query_only(config_for(&restored_db, true))
        .await
        .expect("open restored DB on fresh pool");
    let (restored_logs_count, restored_runs_count, restored_events_count): (usize, usize, usize) = {
        let conn = restored_runtime.pool().get().expect("pool get restored");
        let logs: i64 = conn
            .query_row("SELECT COUNT(*) FROM logs", [], |row| row.get(0))
            .expect("count restored logs");
        let runs: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_runs", [], |row| row.get(0))
            .expect("count restored runs");
        let events: i64 = conn
            .query_row("SELECT COUNT(*) FROM agent_run_events", [], |row| {
                row.get(0)
            })
            .expect("count restored events");
        (logs as usize, runs as usize, events as usize)
    };
    assert_eq!(restored_logs_count, 7); // 1 legacy schema-43 row + 6 canonical AI rows
    assert_eq!(restored_runs_count, 3);
    assert_eq!(restored_events_count, 6);

    let listed = restored_runtime
        .service()
        .observatory_runs(AgentRunQuery::default(), None, 25)
        .await
        .expect("query restored runs");
    assert_eq!(listed.items.len(), 3);
    assert!(restored_runtime.shutdown(Duration::from_secs(5)).await);

    let proof = RunbookTabletopProof {
        schema: 1,
        starting_schema_version,
        upgraded_schema_version,
        legacy_log_preserved,
        projected_runs,
        projected_events,
        live_overwrite_refused,
        disable_rollback_enabled_flag,
        disable_rollback_preserved_runs,
        restored_integrity_ok,
        restored_foreign_key_violations,
        restored_logs_count,
        restored_runs_count,
        restored_events_count,
    };

    let json = serde_json::to_string_pretty(&proof).expect("serialize ao109 proof");
    if let Ok(path) = std::env::var("CORTEX_AO109_REPORT_PATH") {
        let path = Path::new(&path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create proof parent");
        }
        std::fs::write(path, format!("{json}\n")).expect("write ao109 proof");
        eprintln!("AO-109 proof written to {}", path.display());
    }
}
