//! Schema extension and batch pattern ack/snooze queries for `error_signatures`.

use anyhow::Result;
use chrono::{Duration, SecondsFormat, Utc};
use rusqlite::{Connection, params};

use super::pool::DbPool;

/// Migration 65a: add `snoozed_until` column on `error_signatures` so patterns
/// can be temporarily snoozed and resurface automatically on expiry.
pub(super) fn install_schema(conn: &Connection) -> rusqlite::Result<()> {
    let table_exists: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'error_signatures'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|count| count > 0)?;
    if !table_exists {
        return Ok(());
    }
    let has_column: bool = conn
        .prepare("PRAGMA table_info(error_signatures)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .filter_map(std::result::Result::ok)
        .any(|name| name == "snoozed_until");
    if !has_column {
        conn.execute_batch("ALTER TABLE error_signatures ADD COLUMN snoozed_until TEXT;")?;
    }
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_error_signatures_snoozed_until
             ON error_signatures(snoozed_until)
             WHERE snoozed_until IS NOT NULL;",
    )
}

#[derive(Debug, Clone)]
pub(crate) struct PatternAckOutcome {
    pub matched_hashes: Vec<String>,
    pub acknowledged_at: Option<String>,
    pub snoozed_until: Option<String>,
}

/// Acknowledge or snooze all signatures matching either explicit `signature_hashes`
/// or a case-insensitive substring `pattern` on `template`.
pub(crate) fn ack_or_snooze_pattern(
    pool: &DbPool,
    normalizer_version: i64,
    pattern: Option<&str>,
    signature_hashes: &[String],
    snooze_minutes: Option<u64>,
    actor: &str,
    notes: Option<&str>,
) -> Result<PatternAckOutcome> {
    let now = Utc::now();
    let now_iso = now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let snoozed_until = snooze_minutes.map(|mins| {
        (now + Duration::minutes(mins as i64)).to_rfc3339_opts(SecondsFormat::Millis, true)
    });
    let ack_at = if snoozed_until.is_none() {
        Some(now_iso.clone())
    } else {
        None
    };

    let mut conn = crate::db::write_conn(pool)?;
    let tx = conn.transaction()?;

    let mut target_hashes: Vec<String> = Vec::new();
    if !signature_hashes.is_empty() {
        let placeholders = std::iter::repeat_n("?", signature_hashes.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT signature_hash FROM error_signatures
             WHERE normalizer_version = ?1 AND signature_hash IN ({placeholders})"
        );
        let mut stmt = tx.prepare(&sql)?;
        let mut values: Vec<rusqlite::types::Value> =
            Vec::with_capacity(signature_hashes.len() + 1);
        values.push(rusqlite::types::Value::Integer(normalizer_version));
        for hash in signature_hashes {
            values.push(rusqlite::types::Value::Text(hash.clone()));
        }
        let rows = stmt
            .query_map(rusqlite::params_from_iter(values), |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        target_hashes.extend(rows);
    }

    if let Some(pat) = pattern.map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = escape_like(pat);
        let like_arg = format!("%{escaped}%");
        let mut stmt = tx.prepare(
            "SELECT signature_hash FROM error_signatures
             WHERE normalizer_version = ?1
               AND LOWER(template) LIKE LOWER(?2) ESCAPE '\\'
             LIMIT 500",
        )?;
        let rows = stmt
            .query_map(params![normalizer_version, like_arg], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for hash in rows {
            if !target_hashes.contains(&hash) {
                target_hashes.push(hash);
            }
        }
    }

    // `error_signature_ack_events.event_type` enforces CHECK (event_type IN ('ack','unack')).
    // Record snooze audits with `event_type = "ack"` and the explicit expiry timestamp in notes.
    let event_type = "ack";
    let event_notes = match (&snoozed_until, notes) {
        (Some(until), Some(n)) => Some(format!("snoozed until {until}: {n}")),
        (Some(until), None) => Some(format!("snoozed until {until}")),
        (None, Some(n)) => Some(n.to_string()),
        (None, None) => None,
    };

    for hash in &target_hashes {
        super::error_signatures::record_ack_event(
            &tx,
            hash,
            normalizer_version,
            event_type,
            actor,
            event_notes.as_deref(),
        )?;
        if let Some(ref until) = snoozed_until {
            tx.execute(
                "UPDATE error_signatures
                 SET snoozed_until = ?3
                 WHERE signature_hash = ?1 AND normalizer_version = ?2",
                params![hash, normalizer_version, until],
            )?;
        } else {
            tx.execute(
                "UPDATE error_signatures
                 SET acknowledged_at = ?3, acknowledged_by = ?4, snoozed_until = NULL
                 WHERE signature_hash = ?1 AND normalizer_version = ?2",
                params![hash, normalizer_version, now_iso, actor],
            )?;
        }
    }

    tx.commit()?;
    Ok(PatternAckOutcome {
        matched_hashes: target_hashes,
        acknowledged_at: ack_at,
        snoozed_until,
    })
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}
