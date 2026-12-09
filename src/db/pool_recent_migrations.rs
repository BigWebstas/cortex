//! Recent schema migrations extracted from `db::pool` to respect module-size
//! ceilings without changing migration ordering or idempotency semantics.

use anyhow::Result;
use rusqlite::Connection;

pub(super) fn run_tail_migrations(
    conn: &mut Connection,
    migration_applied: impl Fn(&Connection, i64) -> rusqlite::Result<bool>,
) -> Result<()> {
    // Migration 63 installs only the derived host attribution schema. Historical
    // rows are projected in bounded background batches after startup.
    if !migration_applied(conn, 63)? {
        let tx = conn.transaction()?;
        super::host_attribution::install_schema(&tx)?;
        tx.execute("INSERT INTO schema_migrations(version) VALUES(63)", [])?;
        tx.commit()?;
        tracing::info!("Migration 63: forwarded device attribution projection ready");
    }

    // Migration 64: token counts that providers report per model call.
    if !migration_applied(conn, 64)? {
        let tx = conn.transaction()?;
        super::ai_usage::install_schema(&tx)?;
        tx.execute("INSERT INTO schema_migrations(version) VALUES(64)", [])?;
        tx.commit()?;
    }

    // Migration 65: error signature snoozing + saved shareable investigations.
    if !migration_applied(conn, 65)? {
        let tx = conn.transaction()?;
        super::error_snooze::install_schema(&tx)?;
        super::saved_investigations::install_schema(&tx)?;
        tx.execute("INSERT INTO schema_migrations(version) VALUES(65)", [])?;
        tx.commit()?;
        tracing::info!("Migration 65: error snooze and saved investigations schema ready");
    }

    Ok(())
}
