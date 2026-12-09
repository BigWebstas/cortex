//! Schema extension and batch pattern ack/snooze queries for `error_signatures`.

use std::collections::HashMap;

use anyhow::Result;
use chrono::{Duration, SecondsFormat, Utc};
use rusqlite::{Connection, params, params_from_iter, types::Value};

use super::error_signatures::SignatureRow;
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

pub(crate) struct UnaddressedScanResult {
    pub rows: Vec<SignatureRow>,
    pub filtered_count: usize,
    pub candidate_rows: usize,
}

/// Stream candidate signatures in `last_seen_at DESC` order on one connection
/// (stopping immediately once `requested_limit` non-noise rows are collected,
/// capped at `scan_cap`) and then hydrate `count_last_1h` in one indexed query
/// over `idx_error_sig_windows_end` for only the returned hashes.
pub(crate) fn read_unaddressed_filtered(
    pool: &DbPool,
    normalizer_version: i64,
    requested_limit: usize,
    scan_cap: usize,
    include_acknowledged: bool,
    mut is_noise: impl FnMut(&str, &str, &str) -> bool,
) -> Result<UnaddressedScanResult> {
    let conn = pool.get()?;
    let now_iso = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let cap = scan_cap.max(1) as i64;

    let mut rows_out = Vec::with_capacity(requested_limit);
    let mut filtered_count = 0usize;
    let mut candidate_rows = 0usize;

    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<SignatureRow> {
        Ok(SignatureRow {
            signature_hash: row.get(0)?,
            template: row.get(1)?,
            sample_message: row.get(2)?,
            sample_hostname: row.get(3)?,
            sample_app_name: row.get(4)?,
            severity: row.get(5)?,
            first_seen_at: row.get(6)?,
            last_seen_at: row.get(7)?,
            total_count: row.get(8)?,
            count_last_1h: 0,
            acknowledged_at: row.get(9)?,
            snoozed_until: row.get(10)?,
        })
    };

    if include_acknowledged {
        let mut stmt = conn.prepare(
            "SELECT signature_hash, template, sample_message, sample_hostname,
                    sample_app_name, severity, first_seen_at, last_seen_at,
                    total_count, acknowledged_at, snoozed_until
             FROM error_signatures INDEXED BY idx_error_sigs_last_seen
             WHERE normalizer_version = ?1
             ORDER BY last_seen_at DESC
             LIMIT ?2",
        )?;
        let iter = stmt.query_map(params![normalizer_version, cap], map_row)?;
        for item in iter {
            let sig = item?;
            candidate_rows += 1;
            if is_noise(&sig.severity, &sig.template, &sig.sample_message) {
                filtered_count += 1;
                continue;
            }
            rows_out.push(sig);
            if rows_out.len() == requested_limit {
                break;
            }
        }
    } else {
        let mut stmt = conn.prepare(
            "SELECT signature_hash, template, sample_message, sample_hostname,
                    sample_app_name, severity, first_seen_at, last_seen_at,
                    total_count, acknowledged_at, snoozed_until
             FROM error_signatures INDEXED BY idx_error_sigs_last_seen
             WHERE normalizer_version = ?1
               AND acknowledged_at IS NULL
               AND (snoozed_until IS NULL OR snoozed_until <= ?2)
             ORDER BY last_seen_at DESC
             LIMIT ?3",
        )?;
        let iter = stmt.query_map(params![normalizer_version, now_iso, cap], map_row)?;
        for item in iter {
            let sig = item?;
            candidate_rows += 1;
            if is_noise(&sig.severity, &sig.template, &sig.sample_message) {
                filtered_count += 1;
                continue;
            }
            rows_out.push(sig);
            if rows_out.len() == requested_limit {
                break;
            }
        }
    }

    populate_counts_last_1h(&conn, normalizer_version, &mut rows_out)?;
    Ok(UnaddressedScanResult {
        rows: rows_out,
        filtered_count,
        candidate_rows,
    })
}

/// Hydrate `count_last_1h` for a bounded slice of signatures using
/// `idx_error_sig_windows_end` (`window_end >= cutoff_1h`) so SQLite never
/// falls back to full-scanning historical rows in `error_signature_windows`.
pub(crate) fn populate_counts_last_1h(
    conn: &Connection,
    normalizer_version: i64,
    rows: &mut [SignatureRow],
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let cutoff_1h = Utc::now()
        .checked_sub_signed(chrono::TimeDelta::hours(1))
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
        .unwrap_or_default();

    let mut counts: HashMap<String, i64> = HashMap::with_capacity(rows.len());
    for chunk in rows.chunks(500) {
        let placeholders = std::iter::repeat_n("?", chunk.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT signature_hash, COALESCE(SUM(count_in_window), 0)
             FROM error_signature_windows INDEXED BY idx_error_sig_windows_end
             WHERE window_end >= ?1
               AND normalizer_version = ?2
               AND signature_hash IN ({placeholders})
             GROUP BY signature_hash"
        );
        let mut bound: Vec<Value> = Vec::with_capacity(chunk.len() + 2);
        bound.push(Value::Text(cutoff_1h.clone()));
        bound.push(Value::Integer(normalizer_version));
        for row in chunk {
            bound.push(Value::Text(row.signature_hash.clone()));
        }
        let mut stmt = conn.prepare(&sql)?;
        let mapped = stmt.query_map(params_from_iter(bound), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for item in mapped {
            let (hash, count) = item?;
            counts.insert(hash, count);
        }
    }
    for row in rows {
        row.count_last_1h = counts.get(&row.signature_hash).copied().unwrap_or(0);
    }
    Ok(())
}

/// Prune `error_signature_windows` rows older than `retention_days` in bounded
/// batches using `idx_error_sig_windows_end` so the window history table cannot
/// grow without bound. `retention_days == 0` disables pruning.
pub fn purge_old_error_signature_windows(
    pool: &DbPool,
    retention_days: u32,
    chunk_size: usize,
) -> Result<usize> {
    if retention_days == 0 {
        return Ok(0);
    }
    let cutoff = Utc::now()
        .checked_sub_signed(chrono::TimeDelta::days(i64::from(retention_days)))
        .ok_or_else(|| {
            anyhow::anyhow!("date arithmetic overflow for retention_days={retention_days}")
        })?
        .to_rfc3339_opts(SecondsFormat::Millis, true);
    let batch = chunk_size.max(1) as i64;
    let mut total_deleted: usize = 0;

    loop {
        let conn = crate::db::write_conn(pool)?;
        let deleted = conn.execute(
            "DELETE FROM error_signature_windows WHERE rowid IN (
                 SELECT rowid FROM error_signature_windows INDEXED BY idx_error_sig_windows_end
                 WHERE window_end < ?1
                 LIMIT ?2
             )",
            params![cutoff, batch],
        )?;
        total_deleted += deleted;
        drop(conn);
        if deleted == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    if total_deleted > 0 {
        tracing::info!(
            deleted = total_deleted,
            cutoff = %cutoff,
            "Purged old error_signature_windows rows"
        );
    }
    Ok(total_deleted)
}
