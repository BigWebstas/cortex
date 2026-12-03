//! Early additive column migrations, kept apart from the pool's startup sequence.

use rusqlite::Connection;

use super::pool::add_column_if_missing;

pub(super) fn apply_migration_13(conn: &Connection) -> rusqlite::Result<()> {
    // Explicit transaction keeps index/version updates atomic, while each ALTER is
    // guarded so manually repaired or partially migrated DBs can converge instead
    // of failing on duplicate columns with no version row.
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| {
        add_column_if_missing(conn, "logs", "http_status", "INTEGER")?;
        add_column_if_missing(conn, "logs", "auth_outcome", "TEXT")?;
        add_column_if_missing(conn, "logs", "dns_blocked", "INTEGER")?;
        add_column_if_missing(conn, "logs", "event_action", "TEXT")?;
        add_column_if_missing(conn, "logs", "parse_error", "TEXT")?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_logs_http_status_time
                 ON logs(http_status, timestamp) WHERE http_status IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_logs_auth_outcome_time
                 ON logs(auth_outcome, timestamp) WHERE auth_outcome IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_logs_dns_blocked_time
                 ON logs(dns_blocked, timestamp) WHERE dns_blocked IS NOT NULL;
             CREATE INDEX IF NOT EXISTS idx_logs_event_action_time
                 ON logs(event_action, timestamp) WHERE event_action IS NOT NULL;
             INSERT OR IGNORE INTO schema_migrations (version) VALUES (13);",
        )
    })();

    match result {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(error)
        }
    }
}

// Migration 22: source watermark for the AI session rollup (bead cortex-g33v).
// The background refresh recomputed the full GROUP-BY over `logs` every cadence
// even when no AI rows had changed. These two columns record the source-side
// `(COUNT(*), MAX(id))` of AI rows captured by the last refresh; the refresh
// task compares the live watermark against them and skips the recompute when
// nothing changed. Both default to 0 so the first post-migration refresh always
// runs (live watermark > 0 whenever AI rows exist, and `refreshed_at` is still
// NULL regardless).
//
// Wrapped in an explicit BEGIN IMMEDIATE / COMMIT-or-ROLLBACK transaction so a
// crash between the two ALTERs and the version marker rolls back BOTH columns
// and the marker atomically — the previous bare `execute_batch` auto-committed
// each statement, leaving a half-applied DB that bricked `init_pool` on restart
// with "duplicate column name". Each ALTER is guarded with `add_column_if_missing`
// so a partially-applied DB (columns present, marker absent) converges on retry.
pub(super) fn apply_migration_22(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("BEGIN IMMEDIATE;")?;
    let result = (|| {
        add_column_if_missing(
            conn,
            "ai_session_rollup_meta",
            "source_row_count",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        add_column_if_missing(
            conn,
            "ai_session_rollup_meta",
            "source_max_id",
            "INTEGER NOT NULL DEFAULT 0",
        )?;
        conn.execute_batch("INSERT OR IGNORE INTO schema_migrations (version) VALUES (22);")
    })();

    match result {
        Ok(()) => conn.execute_batch("COMMIT;"),
        Err(error) => {
            let _ = conn.execute_batch("ROLLBACK;");
            Err(error)
        }
    }
}
