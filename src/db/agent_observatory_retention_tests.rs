use chrono::{DateTime, Utc};
use rusqlite::params;

use super::*;
use crate::config::StorageConfig;
use crate::db::agent_observatory::latest_outbox_id;
use crate::db::{DbPool, init_pool};

fn test_pool() -> (tempfile::TempDir, DbPool) {
    let dir = tempfile::tempdir().unwrap();
    let storage = StorageConfig::for_test(dir.path().join("ao097-retention.db"));
    let pool = init_pool(&storage).unwrap();
    (dir, pool)
}

fn ts(rfc3339: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(rfc3339)
        .unwrap()
        .with_timezone(&Utc)
}

fn count(pool: &DbPool, table: &str) -> i64 {
    pool.get()
        .unwrap()
        .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn retention_dry_run_matches_apply_exact_counts_repeated_apply_is_zero_and_fks_stay_clean() {
    let (_dir, pool) = test_pool();
    let now = ts("2026-10-01T00:00:00Z");
    let options_dry = ObservatoryRetentionOptions {
        retention: AgentObservatoryRetentionConfig {
            events_days: 90,
            spans_days: 30,
            metrics_days: 30,
            repository_observations_days: 90,
            removed_worktrees_days: 365,
        },
        outbox_retention_secs: 86_400,
        chunk_size: 2,
        dry_run: true,
    };

    let conn = pool.get().unwrap();

    // Canonical log row that must NEVER be deleted by observatory retention.
    conn.execute(
        "INSERT INTO logs(id, timestamp, hostname, severity, message, raw, source_ip)
         VALUES (100, '2025-01-01T00:00:00Z', 'devhost', 'err', 'kept high-sev log', 'raw', '127.0.0.1:514')",
        [],
    )
    .unwrap();

    // Repository + 4 worktrees:
    // wt_expired_unref: removed > 365d ago, only terminal run relation -> DELETE relation + worktree
    // wt_expired_active: removed > 365d ago, referenced by active run -> KEEP
    // wt_expired_commit: removed > 365d ago, referenced by agent_run_commits -> KEEP
    // wt_fresh_removed: removed 10d ago -> KEEP
    conn.execute(
        "INSERT INTO repositories(id, repository_key, hostname, common_git_dir, primary_path, display_name, first_seen_at, last_seen_at)
         VALUES (1, 'repo:1', 'devhost', '/repo/.git', '/repo', 'repo', '2024-01-01T00:00:00Z', '2026-09-30T00:00:00Z')",
        [],
    )
    .unwrap();
    for (id, key, path, removed_at) in [
        (
            10,
            "wt:expired-unref",
            "/repo/wt-old",
            Some("2025-01-01T00:00:00Z"),
        ),
        (
            11,
            "wt:expired-active",
            "/repo/wt-active",
            Some("2025-01-01T00:00:00Z"),
        ),
        (
            12,
            "wt:expired-commit",
            "/repo/wt-commit",
            Some("2025-01-01T00:00:00Z"),
        ),
        (
            13,
            "wt:fresh-removed",
            "/repo/wt-fresh",
            Some("2026-09-20T00:00:00Z"),
        ),
    ] {
        conn.execute(
            "INSERT INTO repository_worktrees(id, worktree_key, repository_id, hostname, path, git_dir, branch_name, first_seen_at, last_seen_at, removed_at)
             VALUES (?1, ?2, 1, 'devhost', ?3, '/repo/.git', 'main', '2024-01-01T00:00:00Z', '2025-01-01T00:00:00Z', ?4)",
            params![id, key, path, removed_at],
        )
        .unwrap();
    }

    // Exact Git commit (must NEVER be deleted by detail retention).
    conn.execute(
        "INSERT INTO git_commits(id, repository_id, sha, subject, first_observed_at, last_observed_at)
         VALUES (1, 1, '0123456789abcdef0123456789abcdef01234567', 'kept commit', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')",
        [],
    )
    .unwrap();

    // Terminal run (summary must survive!) and active run.
    conn.execute(
        "INSERT INTO agent_runs(
            id, run_key, native_session_id, tool, hostname, primary_worktree_id, primary_branch,
            status, status_reason, status_observed_at, started_at, last_activity_at, ended_at,
            event_count, error_count, freshness_json
         ) VALUES (
            1, 'run:terminal', 's1', 'claude', 'devhost', 10, 'old-branch',
            'completed', 'done', '2025-06-01T00:00:00Z', '2025-06-01T00:00:00Z', '2025-06-01T00:00:00Z', '2025-06-01T00:00:00Z',
            6, 0, '{\"transcript\":{\"state\":\"fresh\"}}'
         )",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_runs(
            id, run_key, native_session_id, tool, hostname, primary_worktree_id, primary_branch,
            status, status_reason, status_observed_at, started_at, last_activity_at,
            event_count, error_count, freshness_json
         ) VALUES (
            2, 'run:active', 's2', 'codex', 'devhost', 11, 'active-branch',
            'active', 'working', '2026-09-30T00:00:00Z', '2026-09-30T00:00:00Z', '2026-09-30T00:00:00Z',
            1, 0, '{}'
         )",
        [],
    )
    .unwrap();

    // Worktree relations:
    // - run 1 (terminal) -> wt 10 (expired & unreferenced) => DELETED
    // - run 2 (active) -> wt 11 (expired but active run) => KEPT
    // - run 1 (terminal) -> wt 13 (fresh removed) => KEPT
    for (rel_key, run_id, wt_id) in [
        ("rel:wt10", 1, 10),
        ("rel:wt11", 2, 11),
        ("rel:wt13", 1, 13),
    ] {
        conn.execute(
            "INSERT INTO agent_run_worktrees(relation_key, run_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, is_primary, first_seen_at, last_seen_at)
             VALUES (?1, ?2, ?3, 'command_cwd', 'agent-command', 'verified', 0.98, 1, '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z')",
            params![rel_key, run_id, wt_id],
        )
        .unwrap();
    }

    // Commit attribution referencing wt 12 => keeps wt 12 AND commit attribution alive.
    conn.execute(
        "INSERT INTO agent_run_commits(relation_key, run_id, commit_id, worktree_id, evidence_kind, evidence_source, trust_level, confidence, first_seen_at, last_seen_at)
         VALUES ('rc:1', 1, 1, 12, 'command_cwd', 'git', 'verified', 0.98, '2025-06-01T00:00:00Z', '2025-06-01T00:00:00Z')",
        [],
    )
    .unwrap();

    // 1. Outbox: 2 expired (one by expires_at, one by created_at < now-86400s), 1 fresh.
    conn.execute(
        "INSERT INTO agent_stream_outbox(outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
         VALUES
           ('ob:exp-1', 1, 'run.event', '2026-09-29T00:00:00Z', '{}', '2026-09-28T00:00:00Z'),
           ('ob:exp-2', 1, 'run.event', '2099-01-01T00:00:00Z', '{}', '2026-09-20T00:00:00Z'),
           ('ob:fresh', 2, 'run.event', '2026-10-02T00:00:00Z', '{}', '2026-09-30T23:00:00Z')",
        [],
    )
    .unwrap();
    let head_before = latest_outbox_id(&conn).unwrap();

    // 2. Metric points: 1 expired (>30d), 1 fresh.
    conn.execute(
        "INSERT INTO otel_metric_points(point_key, metric_name, instrument_kind, time_unix_nano, value_json, received_at)
         VALUES
           ('mp:old', 'gen_ai.tokens', 'sum', 1000, '{\"as_int\":1}', '2026-08-01T00:00:00Z'),
           ('mp:new', 'gen_ai.tokens', 'sum', 2000, '{\"as_int\":2}', '2026-09-25T00:00:00Z')",
        [],
    )
    .unwrap();

    // 3. Spans: 1 expired (>30d), 1 fresh.
    let old_trace = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let old_span = "1111111111111111";
    let new_trace = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let new_span = "2222222222222222";
    conn.execute(
        "INSERT INTO otel_spans(trace_id, span_id, span_name, span_kind, start_time_unix_nano, end_time_unix_nano, duration_nano, received_at)
         VALUES
           (?1, ?2, 'old-span', 1, 100, 200, 100, '2026-08-01T00:00:00Z'),
           (?3, ?4, 'new-span', 1, 300, 400, 100, '2026-09-25T00:00:00Z')",
        params![old_trace, old_span, new_trace, new_span],
    )
    .unwrap();

    // 5. Repository observations: 1 expired (>90d), 1 fresh.
    conn.execute(
        "INSERT INTO repository_observations(observation_key, repository_id, worktree_id, observed_at, observation_kind, summary)
         VALUES
           ('obs:old', 1, 10, '2026-01-01T00:00:00Z', 'status', 'old obs'),
           ('obs:new', 1, 13, '2026-09-25T00:00:00Z', 'status', 'new obs')",
        [],
    )
    .unwrap();

    // 4. Run events (6 on run 1):
    // - ev:old-missing-log (source_log_id=999 missing, >90d) => DELETE
    // - ev:old-live-log (source_log_id=100 still in logs, >90d) => KEEP (source detail not expired!)
    // - ev:old-expired-span (backed by old_span, >90d) => DELETE
    // - ev:old-expired-metric (backed by mp:old, >90d) => DELETE
    // - ev:old-expired-obs (backed by obs:old on wt 10, >90d) => DELETE (also frees wt 10!)
    // - ev:fresh (within 90d) => KEEP
    conn.execute(
        "INSERT INTO agent_run_events(event_key, run_id, worktree_id, observed_at, ingested_at, event_kind, source_kind, source_id, source_log_id, trace_id, span_id, summary)
         VALUES
           ('ev:old-missing-log',   1, 10,   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'command',    'logs',                    '999',     999,  NULL, NULL, 'expired log'),
           ('ev:old-live-log',      1, NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'command',    'logs',                    '100',     100,  NULL, NULL, 'live log'),
           ('ev:old-expired-span',  1, NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'otlp_span',  'otel_spans',              '1',       NULL, ?1,   ?2,   'expired span'),
           ('ev:old-expired-metric',1, NULL, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'otlp_metric','otel_metric_points',      'mp:old',  NULL, NULL, NULL, 'expired metric'),
           ('ev:old-expired-obs',   1, 10,   '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', 'git_status', 'repository_observations', 'obs:old', NULL, NULL, NULL, 'expired obs'),
           ('ev:fresh',             1, NULL, '2026-09-25T00:00:00Z', '2026-09-25T00:00:00Z', 'transcript', 'logs',                    '200',     NULL, NULL, NULL, 'fresh event')",
        params![old_trace, old_span],
    )
    .unwrap();

    // 7. Trace relations: 1 backed by expired span (>30d) => DELETE, 1 backed by fresh span => KEEP.
    conn.execute(
        "INSERT INTO agent_run_trace_relations(relation_key, trace_id, span_id, run_id, identifier_namespace, evidence_kind, confidence, reason, projection_version, observed_at)
         VALUES
           ('tr:old', ?1, ?2, 1, 'session.id', 'exact_provider_id', 0.99, 'matched', 1, '2026-08-01T00:00:00Z'),
           ('tr:new', ?3, ?4, 2, 'session.id', 'exact_provider_id', 0.99, 'matched', 1, '2026-09-25T00:00:00Z')",
        params![old_trace, old_span, new_trace, new_span],
    )
    .unwrap();
    drop(conn);

    // Dry run must compute exact expected counts and mutate nothing.
    let dry = purge_agent_observatory_at(&pool, now, &options_dry).unwrap();
    assert!(dry.dry_run);
    assert_eq!(dry.outbox_deleted, 2);
    assert_eq!(dry.metric_points_deleted, 1);
    assert_eq!(dry.spans_deleted, 1);
    assert_eq!(dry.run_events_deleted, 4);
    assert_eq!(dry.runs_marked_detail_pruned, 1);
    assert_eq!(dry.repository_observations_deleted, 1);
    assert_eq!(dry.removed_worktree_relations_deleted, 1);
    assert_eq!(dry.removed_worktrees_deleted, 1);
    assert_eq!(dry.orphan_trace_relations_deleted, 1);
    assert_eq!(dry.orphan_actors_deleted, 0);

    // Verify dry run mutated zero tables.
    assert_eq!(count(&pool, "agent_stream_outbox"), 3);
    assert_eq!(count(&pool, "agent_run_events"), 6);
    assert_eq!(count(&pool, "repository_worktrees"), 4);

    // Apply run must match dry-run counts on EVERY field.
    let options_apply = ObservatoryRetentionOptions {
        dry_run: false,
        ..options_dry
    };
    let applied = purge_agent_observatory_at(&pool, now, &options_apply).unwrap();
    assert!(!applied.dry_run);
    assert_eq!(
        ObservatoryRetentionReport {
            dry_run: true,
            ..applied.clone()
        },
        dry
    );

    // Verify post-apply survivors.
    assert_eq!(
        count(&pool, "logs"),
        1,
        "canonical logs must remain untouched"
    );
    assert_eq!(
        count(&pool, "agent_runs"),
        2,
        "terminal run summary must outlive event detail"
    );
    assert_eq!(
        count(&pool, "git_commits"),
        1,
        "exact commit metadata must outlive event detail"
    );
    assert_eq!(count(&pool, "agent_run_commits"), 1);
    assert_eq!(count(&pool, "agent_stream_outbox"), 1);
    assert_eq!(count(&pool, "otel_metric_points"), 1);
    assert_eq!(count(&pool, "otel_spans"), 1);
    assert_eq!(count(&pool, "agent_run_events"), 2);
    assert_eq!(count(&pool, "repository_observations"), 1);
    assert_eq!(count(&pool, "repository_worktrees"), 3);
    assert_eq!(count(&pool, "agent_run_worktrees"), 2);
    assert_eq!(count(&pool, "agent_run_trace_relations"), 1);

    // Verify terminal run freshness records detail pruning while keeping existing lanes,
    // and primary_worktree_id cleared cleanly while primary_branch stays intact.
    let conn = pool.get().unwrap();
    let (freshness, primary_wt, primary_branch, event_count): (
        String,
        Option<i64>,
        Option<String>,
        i64,
    ) = conn
        .query_row(
            "SELECT freshness_json, primary_worktree_id, primary_branch, event_count
               FROM agent_runs WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    let freshness_val: serde_json::Value = serde_json::from_str(&freshness).unwrap();
    assert_eq!(freshness_val["transcript"]["state"], "fresh");
    assert_eq!(freshness_val["detail_retention"]["pruned"], true);
    assert_eq!(primary_wt, None);
    assert_eq!(primary_branch.as_deref(), Some("old-branch"));
    assert_eq!(event_count, 6);

    // Outbox high-water sequence must survive deletion so StreamHub cursor expiry still works.
    assert_eq!(latest_outbox_id(&conn).unwrap(), head_before);

    // Foreign-key check and SQLite integrity check must be clean.
    assert!(
        foreign_key_violations(&conn).unwrap().is_empty(),
        "PRAGMA foreign_key_check must report zero violations"
    );
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok");
    drop(conn);

    // Repeated apply immediately after must delete zero rows.
    let second = purge_agent_observatory_at(&pool, now, &options_apply).unwrap();
    assert_eq!(second.total_deleted(), 0);
    assert_eq!(second.runs_marked_detail_pruned, 0);
}

#[test]
fn retention_deletes_multi_chunk_expired_rows_boundedly() {
    let (_dir, pool) = test_pool();
    let now = ts("2026-10-01T00:00:00Z");
    let conn = pool.get().unwrap();
    conn.execute(
        "INSERT INTO agent_runs(
            id, run_key, native_session_id, tool, hostname,
            status, status_reason, status_observed_at, started_at, last_activity_at
         ) VALUES (
            1, 'run:chunk', 'sc', 'claude', 'devhost',
            'completed', 'done', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z', '2025-01-01T00:00:00Z'
         )",
        [],
    )
    .unwrap();
    for i in 0..11 {
        conn.execute(
            "INSERT INTO agent_stream_outbox(outbox_key, run_id, stream_event_type, expires_at, payload_json, created_at)
             VALUES (?1, 1, 'run.event', '2026-09-01T00:00:00Z', '{}', '2026-09-01T00:00:00Z')",
            [format!("ob:{i}")],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO otel_metric_points(point_key, metric_name, instrument_kind, time_unix_nano, value_json, received_at)
             VALUES (?1, 'm', 'gauge', ?2, '{\"as_int\":1}', '2026-01-01T00:00:00Z')",
            params![format!("mp:{i}"), i as i64],
        )
        .unwrap();
    }
    drop(conn);

    let options = ObservatoryRetentionOptions {
        retention: AgentObservatoryRetentionConfig::default(),
        outbox_retention_secs: 86_400,
        chunk_size: 3,
        dry_run: false,
    };
    let report = purge_agent_observatory_at(&pool, now, &options).unwrap();
    assert_eq!(report.outbox_deleted, 11);
    assert_eq!(report.metric_points_deleted, 11);
    assert_eq!(count(&pool, "agent_stream_outbox"), 0);
    assert_eq!(count(&pool, "otel_metric_points"), 0);
}
