use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use rusqlite::params;
use sha2::{Digest, Sha256};

use crate::agent_observatory::stream::{Filter, StreamHub};
use crate::app::CortexService;
use crate::config::{AgentObservatoryConfig, StorageConfig};
use crate::db::{
    self, DbPool, LogBatchEntry, ObservatoryRetentionOptions, db_integrity_check, init_pool,
    insert_logs_batch, purge_agent_observatory,
};

const OBSERVATORY_AND_CORE_TABLES: &[(&str, &str)] = &[
    (
        "logs",
        "id, timestamp, hostname, severity, message, ai_session_id",
    ),
    (
        "repositories",
        "id, repository_key, hostname, common_git_dir, primary_path, display_name",
    ),
    (
        "repository_worktrees",
        "id, worktree_key, repository_id, path, branch_name, head_sha",
    ),
    (
        "repository_observations",
        "id, observation_key, repository_id, worktree_id, observed_at, observation_kind, payload_json",
    ),
    (
        "git_commits",
        "id, repository_id, sha, subject, author_name, committed_at",
    ),
    (
        "agent_runs",
        "id, run_key, native_session_id, tool, hostname, status, event_count, freshness_json",
    ),
    (
        "agent_run_actors",
        "id, actor_key, run_id, native_actor_id, actor_type, display_name",
    ),
    (
        "agent_run_worktrees",
        "id, relation_key, run_id, worktree_id, evidence_kind, trust_level, confidence",
    ),
    (
        "agent_run_commits",
        "id, relation_key, run_id, commit_id, worktree_id, evidence_kind, trust_level",
    ),
    (
        "agent_run_events",
        "id, event_key, run_id, actor_id, worktree_id, commit_id, observed_at, event_kind, source_kind, title, payload_json",
    ),
    (
        "agent_projection_cursors",
        "cursor_type, source_name, cursor_value",
    ),
    (
        "agent_stream_outbox",
        "id, outbox_key, run_id, stream_event_type, expires_at, payload_json",
    ),
    (
        "otel_spans",
        "id, trace_id, span_id, span_name, start_time_unix_nano, end_time_unix_nano, attributes_json, received_at",
    ),
    (
        "otel_metric_points",
        "id, point_key, metric_name, instrument_kind, time_unix_nano, value_json, received_at",
    ),
    (
        "agent_run_trace_relations",
        "id, relation_key, trace_id, span_id, run_id, identifier_namespace, evidence_kind, reason",
    ),
];

fn snapshot_counts_and_digests(pool: &DbPool) -> BTreeMap<String, (i64, String)> {
    let conn = pool.get().unwrap();
    let mut out = BTreeMap::new();
    for (table, cols) in OBSERVATORY_AND_CORE_TABLES {
        let count: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        let mut stmt = conn
            .prepare(&format!("SELECT {cols} FROM {table} ORDER BY rowid ASC"))
            .unwrap();
        let col_count = stmt.column_count();
        let mut hasher = Sha256::new();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            for idx in 0..col_count {
                let val = row.get_ref(idx).unwrap();
                hasher.update(format!("{val:?}|").as_bytes());
            }
            hasher.update(b"\n");
        }
        let digest = hex::encode(hasher.finalize());
        out.insert((*table).to_string(), (count, digest));
    }
    out
}

fn seed_full_observatory_fixture(pool: &DbPool) -> (i64, i64) {
    insert_logs_batch(
        pool,
        &[LogBatchEntry {
            timestamp: "2026-11-28T10:00:00.000Z".into(),
            hostname: "devhost".into(),
            facility: Some("ai".into()),
            severity: "info".into(),
            app_name: Some("claude".into()),
            process_id: None,
            message: "canonical backup canary".into(),
            raw: "canonical backup canary".into(),
            source_ip: "127.0.0.1".into(),
            docker_checkpoint: None,
            ai_tool: Some("claude".into()),
            ai_project: Some("/workspace/cortex".into()),
            ai_session_id: Some("sess-backup-1".into()),
            ai_transcript_path: Some("/workspace/cortex/.claude/backup.jsonl".into()),
            metadata_json: Some(r#"{"role":"assistant"}"#.into()),
            http_status: None,
            auth_outcome: None,
            dns_blocked: None,
            event_action: None,
            parse_error: None,
        }],
    )
    .unwrap();

    let conn = pool.get().unwrap();
    let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let now = now.as_str();
    conn.execute(
        "INSERT INTO repositories (repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
         VALUES ('repo-backup-1', 'devhost', '/workspace/cortex/.git', '/workspace/cortex', 'cortex', ?1, ?1)",
        [now],
    )
    .unwrap();
    let repo_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO repository_worktrees
         (worktree_key, repository_id, hostname, path, git_dir, branch_name, head_sha, dirty, first_seen_at, last_seen_at)
         VALUES ('wt-backup-1', ?1, 'devhost', '/workspace/cortex', '/workspace/cortex/.git', 'main', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 0, ?2, ?2)",
        params![repo_id, now],
    )
    .unwrap();
    let wt_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO git_commits (repository_id, sha, subject, author_name, committed_at, first_observed_at, last_observed_at)
         VALUES (?1, 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'feat: backup proof', 'Dev', ?2, ?2, ?2)",
        params![repo_id, now],
    )
    .unwrap();
    let commit_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_runs
         (run_key, native_session_id, tool, hostname, primary_worktree_id, status, status_reason, status_observed_at, started_at, last_activity_at, event_count, freshness_json, metadata_json, created_at, updated_at)
         VALUES ('run-backup-1', 'sess-backup-1', 'claude', 'devhost', ?1, 'active', 'running', ?2, ?2, ?2, 1, '{\"source\":\"backup\"}', '{}', ?2, ?2)",
        params![wt_id, now],
    )
    .unwrap();
    let run_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_run_actors (actor_key, run_id, native_actor_id, actor_type, display_name, started_at, last_activity_at)
         VALUES ('actor-backup-1', ?1, 'primary-1', 'primary', 'claude', ?2, ?2)",
        params![run_id, now],
    )
    .unwrap();
    let actor_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_run_worktrees (relation_key, run_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, is_primary, first_seen_at, last_seen_at)
         VALUES ('rw-backup-1', ?1, ?2, 'cwd', 'transcript', 'verified', 1.0, 1, ?3, ?3)",
        params![run_id, wt_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_commits (relation_key, run_id, commit_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, first_seen_at, last_seen_at)
         VALUES ('rc-backup-1', ?1, ?2, ?3, 'head_transition', 'git', 'verified', 1.0, ?4, ?4)",
        params![run_id, commit_id, wt_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_events
         (event_key, run_id, actor_id, worktree_id, commit_id, observed_at, ingested_at, event_kind, source_kind, source_id, title, summary, payload_json)
         VALUES ('evt-backup-1', ?1, ?2, ?3, ?4, ?5, ?5, 'transcript', 'logs', '1', 'backup event', 'verified across restore', '{\"ok\":true}')",
        params![run_id, actor_id, wt_id, commit_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO repository_observations
         (observation_key, repository_id, worktree_id, observed_at, observation_kind, new_head_sha, summary, payload_json)
         VALUES ('obs-backup-1', ?1, ?2, ?3, 'periodic_reconcile', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 'clean', '{}')",
        params![repo_id, wt_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO otel_spans
         (trace_id, span_id, span_name, span_kind, start_time_unix_nano, end_time_unix_nano, duration_nano, status_code, run_id, attributes_json, resource_json, events_json, links_json, received_at)
         VALUES ('1112131415161718191a1b1c1d1e1f20', '1112131415161718', 'agent.backup.span', 1, 1000, 2500, 1500, 1, ?1, '{\"step\":1}', '{}', '[]', '[]', ?2)",
        params![run_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_run_trace_relations
         (relation_key, trace_id, span_id, run_id, identifier_namespace, evidence_kind, confidence, reason, projection_version, candidate_count, observed_at)
         VALUES ('tr-backup-1', '1112131415161718191a1b1c1d1e1f20', '1112131415161718', ?1, 'gen_ai.session.id', 'exact_provider_id', 1.0, 'matched', 1, 1, ?2)",
        params![run_id, now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO otel_metric_points
         (point_key, metric_name, instrument_kind, unit, time_unix_nano, run_id, attributes_json, resource_json, value_json, received_at)
         VALUES ('mp-backup-1', 'gen_ai.client.token.usage', 'sum', 'tokens', 1000, ?1, '{}', '{}', '{\"as_double\":128.0}', ?2)",
        params![run_id, now],
    )
    .unwrap();
    // Seed two expired outbox rows and one live outbox row so pruning creates
    // a real gap after `expired_outbox_id` before `live_outbox_id`.
    conn.execute(
        "INSERT INTO agent_stream_outbox
         (outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
         VALUES ('outbox-expired-1', ?1, 'run.updated', '2020-01-01T00:00:00.000Z', '{\"run_key\":\"run-backup-1\",\"seq\":1}', '2020-01-01T00:00:00.000Z')",
        params![run_id],
    )
    .unwrap();
    let expired_outbox_id = conn.last_insert_rowid();
    conn.execute(
        "INSERT INTO agent_stream_outbox
         (outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
         VALUES ('outbox-expired-2', ?1, 'run.updated', '2020-01-01T00:01:00.000Z', '{\"run_key\":\"run-backup-1\",\"seq\":2}', '2020-01-01T00:01:00.000Z')",
        params![run_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_stream_outbox
         (outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
         VALUES ('outbox-live-3', ?1, 'run.updated', '2099-01-01T00:00:00.000Z', '{\"run_key\":\"run-backup-1\",\"seq\":3}', ?2)",
        params![run_id, now],
    )
    .unwrap();
    let live_outbox_id = conn.last_insert_rowid();
    drop(conn);

    db::agent_observatory::projection_cursor(pool, "logs").unwrap();
    db::agent_observatory::advance_projection_cursor(pool, "logs", "1").unwrap();
    db::agent_observatory::record_projection_health(pool, "projector", "ok", "projected=1")
        .unwrap();
    (expired_outbox_id, live_outbox_id)
}

#[tokio::test]
async fn backup_and_restore_preserve_all_observatory_tables_checksums_and_integrity() {
    let dir = tempfile::tempdir().unwrap();
    let source_path = dir.path().join("source.db");
    let source_storage = StorageConfig {
        wal_mode: true,
        pool_size: 2,
        ..StorageConfig::for_test(source_path.clone())
    };
    let source_pool = Arc::new(init_pool(&source_storage).unwrap());
    let source_service = CortexService::new(Arc::clone(&source_pool), source_storage.clone());

    // Keep WAL uncheckpointed while a live reader connection is open to prove
    // sqlite3_backup_* captures live WAL commits safely.
    let pinned_reader = source_pool.get().unwrap();
    pinned_reader
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA wal_autocheckpoint=0;")
        .unwrap();

    let (_expired_id, live_outbox_id) = seed_full_observatory_fixture(&source_pool);
    let wal_path = db::sqlite_sidecar_path(&source_path, "wal");
    assert!(
        std::fs::metadata(&wal_path).unwrap().len() > 32,
        "seeded commits must reside in active WAL before online backup"
    );

    let source_snapshot = snapshot_counts_and_digests(&source_pool);
    let source_outbox_seq: i64 = pinned_reader
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'agent_stream_outbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(source_outbox_seq, live_outbox_id);

    // Backup must refuse to overwrite the live source DB path.
    assert!(
        source_service
            .db_backup(Some(source_path.clone()))
            .await
            .is_err()
    );

    let backup_path = dir.path().join("backups").join("observatory-snapshot.db");
    let backup = source_service
        .db_backup(Some(backup_path.clone()))
        .await
        .unwrap();
    assert_eq!(backup.backup_path, backup_path);
    assert!(backup.size_bytes > 0);
    drop(pinned_reader);
    drop(source_service);
    drop(source_pool);

    // Restore onto a brand-new path without reusing any live file handles or WAL sidecars.
    let restore_dir = tempfile::tempdir().unwrap();
    let restored_path = restore_dir.path().join("restored.db");
    std::fs::copy(&backup_path, &restored_path).unwrap();
    assert!(!db::sqlite_sidecar_path(&restored_path, "wal").exists());
    assert!(!db::sqlite_sidecar_path(&restored_path, "shm").exists());

    let restored_storage = StorageConfig {
        wal_mode: true,
        pool_size: 2,
        ..StorageConfig::for_test(restored_path)
    };
    let restored_pool = Arc::new(init_pool(&restored_storage).unwrap());
    let restored_service = CortexService::new(Arc::clone(&restored_pool), restored_storage);

    // Full integrity_check and foreign_key_check on restored DB.
    let integrity = db_integrity_check(&restored_pool, false).unwrap();
    assert_eq!(integrity, vec!["ok".to_string()]);
    let fk_violations: usize = restored_pool
        .get()
        .unwrap()
        .prepare("PRAGMA foreign_key_check")
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .count();
    assert_eq!(fk_violations, 0);

    // Exact semantic counts + SHA-256 digests match across all 15 tables.
    let restored_snapshot = snapshot_counts_and_digests(&restored_pool);
    assert_eq!(restored_snapshot, source_snapshot);
    for (table, (count, _)) in &restored_snapshot {
        assert!(*count >= 1, "restored table {table} must not be empty");
    }

    // sqlite_sequence preserved for strictly monotonic outbox IDs.
    let restored_outbox_seq: i64 = restored_pool
        .get()
        .unwrap()
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'agent_stream_outbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(restored_outbox_seq, source_outbox_seq);

    // High-level Observatory queries succeed against the restored DB.
    let obs_cfg = AgentObservatoryConfig {
        enabled: true,
        ..AgentObservatoryConfig::default()
    };
    let status = restored_service
        .observatory_status(&obs_cfg, StreamHub::new(&obs_cfg.stream).status())
        .await
        .unwrap();
    assert_eq!(status.otlp.spans_count, 1);
    assert_eq!(status.otlp.metric_points_count, 1);
    assert_eq!(status.git_observer.repositories, 1);
    assert_eq!(status.git_observer.active_worktrees, 1);
    assert_eq!(status.stream.outbox_count, 3);

    let detail = restored_service
        .observatory_run("run-backup-1".into())
        .await
        .unwrap();
    assert_eq!(detail.run.run_key, "run-backup-1");
    assert_eq!(detail.actors.len(), 1);
    assert_eq!(detail.worktree_evidence.len(), 1);
    assert!(detail.commit_summary.is_some());
}

#[tokio::test]
async fn restored_stream_outbox_expiry_prunes_cleanly_and_emits_stream_reset() {
    let dir = tempfile::tempdir().unwrap();
    let source_storage = StorageConfig::for_test(dir.path().join("outbox-source.db"));
    let source_pool = Arc::new(init_pool(&source_storage).unwrap());
    let source_service = CortexService::new(Arc::clone(&source_pool), source_storage);
    let (expired_id, live_id) = seed_full_observatory_fixture(&source_pool);

    let backup_path = dir.path().join("outbox-backup.db");
    source_service
        .db_backup(Some(backup_path.clone()))
        .await
        .unwrap();
    drop(source_service);
    drop(source_pool);

    let restore_dir = tempfile::tempdir().unwrap();
    let restored_path = restore_dir.path().join("outbox-restored.db");
    std::fs::copy(&backup_path, &restored_path).unwrap();
    let restored_storage = StorageConfig::for_test(restored_path);
    let restored_pool = Arc::new(init_pool(&restored_storage).unwrap());

    // Retention after restore prunes only the expired outbox row while keeping
    // the live row and preserving the sqlite_sequence high-water mark.
    let report = purge_agent_observatory(
        &restored_pool,
        &ObservatoryRetentionOptions {
            retention: crate::config::AgentObservatoryRetentionConfig::default(),
            outbox_retention_secs: 86_400,
            chunk_size: 100,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(report.outbox_deleted, 2);
    let remaining: i64 = restored_pool
        .get()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM agent_stream_outbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(remaining, 1);
    let seq_after: i64 = restored_pool
        .get()
        .unwrap()
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name = 'agent_stream_outbox'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(seq_after, live_id);

    // An SSE client reconnecting with a pre-prune Last-Event-ID older than the
    // retained window receives stream.reset (cursor_expired) rather than silent gaps.
    let obs_cfg = AgentObservatoryConfig::default();
    let hub = StreamHub::new(&obs_cfg.stream)
        .with_timing(Duration::from_millis(20), Duration::from_secs(5));
    let restored_service = CortexService::new(Arc::clone(&restored_pool), restored_storage);
    let mut sub = hub
        .subscribe(restored_service, Some(expired_id), Filter::default())
        .expect("subscribe slot");
    let frame = tokio::time::timeout(Duration::from_secs(5), sub.next())
        .await
        .unwrap()
        .expect("reset frame");
    assert_eq!(frame.event, "observatory.reset");
    let parsed: serde_json::Value = serde_json::from_str(&frame.data).unwrap();
    assert_eq!(parsed["data"]["reason"], "cursor_expired");
}
