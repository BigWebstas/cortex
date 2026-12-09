use anyhow::Result;
use rusqlite::Connection;
use std::time::Instant;

use crate::config::StorageConfig;

const STARTUP_BUSY_TIMEOUT_MS: i64 = 30_000;
const LARGE_WAL_LOG_THRESHOLD_BYTES: u64 = 64 * 1024 * 1024;
const SLOW_BOOTSTRAP_LOG_THRESHOLD_MS: u128 = 1_000;

/// Open a single direct SQLite connection before `r2d2` spawns all pooled
/// connections so WAL mode setup and any SQLite WAL/hot-journal recovery run
/// serially without hitting `r2d2`'s 6-second pool initialization timeout or
/// triggering an N-connection `PRAGMA journal_mode=WAL` lock stampede.
///
/// The returned connection MUST be kept alive until `Pool::builder().build()`
/// finishes (so SQLite retains the recovered `-shm` index rather than running
/// a close-checkpoint on the sole connection) and dropped immediately afterward.
pub(super) fn bootstrap_sqlite_database(config: &StorageConfig) -> Result<Connection> {
    let wal_path = super::maintenance::sqlite_sidecar_path(&config.db_path, "wal");
    let wal_bytes = std::fs::metadata(&wal_path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let wal_size_mb = wal_bytes / (1024 * 1024);

    if wal_bytes >= LARGE_WAL_LOG_THRESHOLD_BYTES {
        tracing::info!(
            db_path = %config.db_path.display(),
            wal_size_mb,
            "Opening SQLite database with large WAL; completing single-connection WAL recovery before building pool"
        );
    }

    let started = Instant::now();
    let conn = Connection::open(&config.db_path)?;
    conn.pragma_update(None, "busy_timeout", STARTUP_BUSY_TIMEOUT_MS)?;

    let mut journal_mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if config.wal_mode && !journal_mode.eq_ignore_ascii_case("wal") {
        journal_mode = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))?;
    }

    // Force a read transaction against the pager so SQLite finishes any
    // pending WAL index recovery (`walIndexRecover`) or rollback hot-journal
    // recovery on this single connection before `r2d2` spawns the pool.
    let _: i64 = conn.query_row("PRAGMA schema_version", [], |row| row.get(0))?;

    let elapsed_ms = started.elapsed().as_millis();
    if wal_bytes >= LARGE_WAL_LOG_THRESHOLD_BYTES || elapsed_ms >= SLOW_BOOTSTRAP_LOG_THRESHOLD_MS {
        tracing::info!(
            db_path = %config.db_path.display(),
            wal_size_mb,
            journal_mode = %journal_mode,
            elapsed_ms = elapsed_ms as u64,
            "SQLite single-connection startup bootstrap complete"
        );
    }

    Ok(conn)
}
