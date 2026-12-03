use super::*;
use crate::config::StorageConfig;
use crate::db::pool::init_pool;

fn test_pool() -> (DbPool, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let pool = init_pool(&StorageConfig::for_test(dir.path().join("test.db"))).unwrap();
    (pool, dir)
}

fn add_event(
    pool: &DbPool,
    tool: &str,
    session: &str,
    timestamp: &str,
    model: Option<&str>,
    tokens: (u64, u64, u64),
) -> i64 {
    let mut conn = pool.get().unwrap();
    conn.execute(
        "INSERT INTO logs (timestamp, hostname, severity, message, raw, source_ip)
         VALUES (?1, 'host', 'info', 'msg', 'raw', 'agent-ai-transcript://test')",
        [timestamp],
    )
    .unwrap();
    let log_id = conn.last_insert_rowid();
    let tx = conn.transaction().unwrap();
    insert_usage_event_in_tx(
        &tx,
        &UsageEventInsert {
            log_id,
            ai_tool: tool.to_string(),
            ai_session_id: Some(session.to_string()),
            timestamp: timestamp.to_string(),
            model: model.map(str::to_string),
            input_tokens: tokens.0,
            output_tokens: tokens.1,
            cache_read_tokens: tokens.2,
        },
    )
    .unwrap();
    tx.commit().unwrap();
    log_id
}

#[test]
fn totals_group_by_day_and_model_with_session_model_fallback() {
    let (pool, _dir) = test_pool();
    add_event(
        &pool,
        ANTIGRAVITY,
        "s1",
        "2026-11-20T23:59:59.000Z",
        Some("gemini-x"),
        (100, 10, 0),
    );
    // Names no model: takes the model its session named on another step.
    add_event(
        &pool,
        ANTIGRAVITY,
        "s1",
        "2026-11-21T00:00:01.000Z",
        None,
        (50, 5, 200),
    );
    add_event(
        &pool,
        ANTIGRAVITY,
        "s2",
        "2026-11-21T10:00:00.000Z",
        None,
        (7, 3, 0),
    );
    // Another provider and an out-of-window step are not counted.
    add_event(
        &pool,
        "claude",
        "s3",
        "2026-11-21T10:00:00.000Z",
        Some("c"),
        (9_999, 9_999, 9_999),
    );
    add_event(
        &pool,
        ANTIGRAVITY,
        "s1",
        "2026-11-01T00:00:00.000Z",
        Some("gemini-x"),
        (5_000, 5_000, 5_000),
    );

    let usage = antigravity_usage(
        &pool,
        "2026-11-20T00:00:00.000Z",
        "2026-11-22T00:00:00.000Z",
    )
    .unwrap();
    assert_eq!(
        usage.totals,
        TokenTotals {
            input_tokens: 157,
            output_tokens: 18,
            cache_read_tokens: 200,
            requests: 3,
            sessions: 2,
        }
    );
    let days: Vec<_> = usage.by_day.iter().map(|day| day.name.as_str()).collect();
    assert_eq!(days, ["2026-11-21", "2026-11-20"]);
    assert_eq!(usage.by_day[0].totals.requests, 2);
    let models: Vec<_> = usage
        .by_model
        .iter()
        .map(|model| (model.name.as_str(), model.totals.input_tokens))
        .collect();
    assert_eq!(models, [("gemini-x", 150), ("unknown", 7)]);
    assert!(!usage.models_truncated);
}

#[test]
fn replaying_a_step_does_not_double_count() {
    let (pool, _dir) = test_pool();
    let log_id = add_event(
        &pool,
        ANTIGRAVITY,
        "s1",
        "2026-11-21T00:00:00.000Z",
        None,
        (10, 1, 0),
    );
    let mut conn = pool.get().unwrap();
    let tx = conn.transaction().unwrap();
    let inserted = insert_usage_event_in_tx(
        &tx,
        &UsageEventInsert {
            log_id,
            ai_tool: ANTIGRAVITY.to_string(),
            ai_session_id: Some("s1".to_string()),
            timestamp: "2026-11-21T00:00:00.000Z".to_string(),
            model: None,
            input_tokens: 10,
            output_tokens: 1,
            cache_read_tokens: 0,
        },
    )
    .unwrap();
    tx.commit().unwrap();
    drop(conn);
    assert_eq!(inserted, 0);
    let usage = antigravity_usage(
        &pool,
        "2026-11-01T00:00:00.000Z",
        "2026-12-01T00:00:00.000Z",
    )
    .unwrap();
    assert_eq!(usage.totals.requests, 1);
}

#[test]
fn deleting_the_transcript_row_removes_its_usage() {
    let (pool, _dir) = test_pool();
    let log_id = add_event(
        &pool,
        ANTIGRAVITY,
        "s1",
        "2026-11-21T00:00:00.000Z",
        None,
        (10, 1, 0),
    );
    let conn = pool.get().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON").unwrap();
    conn.execute("DELETE FROM logs WHERE id = ?1", [log_id])
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM ai_usage_events", [], |row| row.get(0))
        .unwrap();
    assert_eq!(left, 0);
}

#[test]
fn empty_window_gives_empty_breakdown() {
    let (pool, _dir) = test_pool();
    let usage = antigravity_usage(
        &pool,
        "2026-11-01T00:00:00.000Z",
        "2026-12-01T00:00:00.000Z",
    )
    .unwrap();
    assert_eq!(usage, TokenUsageBreakdown::default());
}
