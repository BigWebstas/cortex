//! Incremental append-only refresh for `ai_session_rollup`.
//!
//! Full rebuilds scan the entire AI partition of `logs` (holding a WAL read
//! snapshot for minutes on multi-GB DBs and blocking WAL checkpoints). When no
//! AI rows at `id <= source_max_id` were deleted, this path aggregates only
//! `id > source_max_id AND id <= cur_max_id` via `INTEGER PRIMARY KEY` range
//! scan and upserts those session deltas in milliseconds.

use anyhow::Result;
use rusqlite::{OptionalExtension, params};

use super::pool::DbPool;
use super::queries::{RollupRefresh, ai_rows_watermark, refresh_ai_session_rollup};

/// Refresh `ai_session_rollup` only when the AI-row partition changed.
///
/// Uses an append-only incremental `UPSERT` over `logs WHERE id > source_max_id`
/// whenever no prior AI rows were deleted, avoiding minutes-long full rebuilds
/// that pin SQLite's WAL read snapshot. Falls back to [`refresh_ai_session_rollup`]
/// when the rollup has never been built or deletions occurred at `id <= source_max_id`.
pub fn refresh_ai_session_rollup_if_stale(pool: &DbPool) -> Result<RollupRefresh> {
    let incremental_watermark = {
        let conn = pool.get()?;
        let (cur_count, cur_max_id) = ai_rows_watermark(&conn)?;
        let stored: Option<(Option<String>, i64, i64)> = conn
            .query_row(
                "SELECT refreshed_at, source_row_count, source_max_id
                 FROM ai_session_rollup_meta WHERE id = 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, Option<String>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                },
            )
            .optional()?;
        match stored {
            Some((Some(_refreshed_at), src_count, src_max_id))
                if src_count == cur_count && src_max_id == cur_max_id =>
            {
                return Ok(RollupRefresh::Skipped);
            }
            Some((Some(_refreshed_at), src_count, src_max_id))
                if cur_max_id > src_max_id && cur_count >= src_count =>
            {
                Some((src_count, src_max_id))
            }
            _ => None,
        }
    };
    if let Some((src_count, src_max_id)) = incremental_watermark
        && let Some(row_count) =
            try_incremental_ai_session_rollup_refresh(pool, src_count, src_max_id)?
    {
        return Ok(RollupRefresh::Refreshed { row_count });
    }
    let row_count = refresh_ai_session_rollup(pool)?;
    Ok(RollupRefresh::Refreshed { row_count })
}

struct TailSessionDelta {
    ai_project: String,
    ai_tool: String,
    ai_session_id: String,
    hostname: String,
    ai_transcript_path: Option<String>,
    first_seen: String,
    last_seen: String,
    event_count: i64,
    title: Option<String>,
    title_provenance: Option<String>,
}

/// Attempt an incremental refresh of `ai_session_rollup` covering only rows
/// inserted after `stored_max_id`.
///
/// Returns `Ok(Some(total_rollup_rows))` if the append-only precondition held
/// and the rollup was updated in place, or `Ok(None)` if deletions/re-indexes
/// occurred at `id <= stored_max_id` and the caller must run a full rebuild.
pub(super) fn try_incremental_ai_session_rollup_refresh(
    pool: &DbPool,
    stored_count: i64,
    stored_max_id: i64,
) -> Result<Option<usize>> {
    let mut conn = pool.get()?;

    // Phase 1: short read snapshot over only `id > stored_max_id`.
    let (snap_count, snap_max_id, deltas) = {
        let read_tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
        let (snap_count, snap_max_id) = ai_rows_watermark(&read_tx)?;
        if snap_max_id <= stored_max_id || snap_count < stored_count {
            read_tx.commit()?;
            return Ok(None);
        }

        // Verify zero deletions occurred at `id <= stored_max_id`: since `id` is
        // monotonic AUTOINCREMENT and `logs` rows are never updated in place,
        // `stored_count + tail_watermark_count == snap_count` holds if and only
        // if every row counted in the previous rollup still exists unchanged.
        let tail_watermark_count: i64 = read_tx.query_row(
            "SELECT COUNT(*) FROM logs NOT INDEXED
             WHERE id > ?1 AND id <= ?2
               AND ai_project IS NOT NULL AND ai_project != ''",
            params![stored_max_id, snap_max_id],
            |row| row.get(0),
        )?;
        if stored_count.saturating_add(tail_watermark_count) != snap_count {
            read_tx.commit()?;
            return Ok(None);
        }

        let mut stmt = read_tx.prepare(
            "WITH eligible AS MATERIALIZED (
               SELECT id, ai_project, ai_tool, ai_session_id, hostname,
                      ai_transcript_path, timestamp,
                      COALESCE(json_extract(metadata_json, '$.session.title'),
                               json_extract(metadata_json, '$.source.title')) AS title,
                      COALESCE(json_extract(metadata_json, '$.session.title_provenance'),
                               json_extract(metadata_json, '$.source.title_provenance')) AS title_provenance
                 FROM logs NOT INDEXED
                WHERE id > ?1 AND id <= ?2
                  AND ai_project IS NOT NULL AND ai_project != ''
                  AND ai_tool IS NOT NULL AND ai_tool != ''
                  AND ai_session_id IS NOT NULL AND ai_session_id != ''
             ),
             latest_titles AS (
               SELECT ai_project, ai_tool, ai_session_id, hostname, title, title_provenance
                 FROM (
                   SELECT ai_project, ai_tool, ai_session_id, hostname, title, title_provenance,
                          ROW_NUMBER() OVER (
                            PARTITION BY ai_project, ai_tool, ai_session_id, hostname
                            ORDER BY id DESC
                          ) AS title_rank
                     FROM eligible WHERE title IS NOT NULL
                 ) WHERE title_rank = 1
             )
             SELECT e.ai_project, e.ai_tool, e.ai_session_id, e.hostname,
                    MIN(e.ai_transcript_path) AS ai_transcript_path,
                    MIN(e.timestamp) AS first_seen,
                    MAX(e.timestamp) AS last_seen,
                    COUNT(*) AS event_count,
                    t.title, t.title_provenance
               FROM eligible e
               LEFT JOIN latest_titles t
                 ON t.ai_project = e.ai_project AND t.ai_tool = e.ai_tool
                AND t.ai_session_id = e.ai_session_id AND t.hostname = e.hostname
              GROUP BY e.ai_project, e.ai_tool, e.ai_session_id, e.hostname,
                       t.title, t.title_provenance",
        )?;
        let deltas = stmt
            .query_map(params![stored_max_id, snap_max_id], |row| {
                Ok(TailSessionDelta {
                    ai_project: row.get(0)?,
                    ai_tool: row.get(1)?,
                    ai_session_id: row.get(2)?,
                    hostname: row.get(3)?,
                    ai_transcript_path: row.get(4)?,
                    first_seen: row.get(5)?,
                    last_seen: row.get(6)?,
                    event_count: row.get(7)?,
                    title: row.get(8)?,
                    title_provenance: row.get(9)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(stmt);
        read_tx.commit()?;
        (snap_count, snap_max_id, deltas)
    };
    drop(conn);

    // Phase 2: apply deltas and advance watermark under serialized write lock.
    let mut write_conn = crate::db::write_conn(pool)?;
    let tx = write_conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    {
        let mut upsert = tx.prepare(
            "INSERT INTO ai_session_rollup
                 (ai_project, ai_tool, ai_session_id, hostname,
                  ai_transcript_path, first_seen, last_seen, event_count,
                  title, title_provenance)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(ai_project, ai_tool, ai_session_id, hostname) DO UPDATE SET
                 ai_transcript_path = CASE
                     WHEN ai_session_rollup.ai_transcript_path IS NULL THEN excluded.ai_transcript_path
                     WHEN excluded.ai_transcript_path IS NULL THEN ai_session_rollup.ai_transcript_path
                     WHEN excluded.ai_transcript_path < ai_session_rollup.ai_transcript_path THEN excluded.ai_transcript_path
                     ELSE ai_session_rollup.ai_transcript_path
                 END,
                 first_seen = MIN(ai_session_rollup.first_seen, excluded.first_seen),
                 last_seen = MAX(ai_session_rollup.last_seen, excluded.last_seen),
                 event_count = ai_session_rollup.event_count + excluded.event_count,
                 title = COALESCE(excluded.title, ai_session_rollup.title),
                 title_provenance = CASE
                     WHEN excluded.title IS NOT NULL THEN excluded.title_provenance
                     ELSE ai_session_rollup.title_provenance
                 END",
        )?;
        for delta in &deltas {
            upsert.execute(params![
                delta.ai_project,
                delta.ai_tool,
                delta.ai_session_id,
                delta.hostname,
                delta.ai_transcript_path,
                delta.first_seen,
                delta.last_seen,
                delta.event_count,
                delta.title,
                delta.title_provenance,
            ])?;
        }
    }
    let row_count: i64 =
        tx.query_row("SELECT COUNT(*) FROM ai_session_rollup", [], |r| r.get(0))?;
    tx.execute(
        "UPDATE ai_session_rollup_meta
            SET refreshed_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now'),
                row_count = ?1,
                source_row_count = ?2,
                source_max_id = ?3
          WHERE id = 1",
        params![row_count, snap_count, snap_max_id],
    )?;
    tx.commit()?;
    Ok(Some(row_count as usize))
}
