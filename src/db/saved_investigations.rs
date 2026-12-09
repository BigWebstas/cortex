//! Persistence for pinned, shareable investigations.

use anyhow::Result;
use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::pool::DbPool;

pub const MAX_SAVED_INVESTIGATIONS: usize = 200;

/// Migration 65b: durable table for pinned & shareable investigation queries.
pub(super) fn install_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS saved_investigations (
             id TEXT PRIMARY KEY,
             title TEXT NOT NULL,
             prompt TEXT NOT NULL,
             host TEXT,
             since TEXT,
             until TEXT,
             created_at TEXT NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_saved_investigations_created
             ON saved_investigations(created_at DESC);",
    )
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedInvestigation {
    pub id: String,
    pub title: String,
    pub prompt: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub struct NewSavedInvestigation {
    pub id: String,
    pub title: String,
    pub prompt: String,
    pub host: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
}

pub fn list_saved_investigations(pool: &DbPool, limit: usize) -> Result<Vec<SavedInvestigation>> {
    let conn = pool.get()?;
    let cap = limit.clamp(1, MAX_SAVED_INVESTIGATIONS) as i64;
    let mut stmt = conn.prepare(
        "SELECT id, title, prompt, host, since, until, created_at
         FROM saved_investigations
         ORDER BY created_at DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt
        .query_map([cap], map_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn get_saved_investigation(pool: &DbPool, id: &str) -> Result<Option<SavedInvestigation>> {
    let conn = pool.get()?;
    let row = conn
        .query_row(
            "SELECT id, title, prompt, host, since, until, created_at
             FROM saved_investigations
             WHERE id = ?1",
            [id],
            map_row,
        )
        .optional()?;
    Ok(row)
}

pub fn insert_saved_investigation(
    pool: &DbPool,
    item: &NewSavedInvestigation,
) -> Result<SavedInvestigation> {
    let created_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    let conn = crate::db::write_conn(pool)?;
    conn.execute(
        "INSERT INTO saved_investigations (id, title, prompt, host, since, until, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            item.id,
            item.title,
            item.prompt,
            item.host,
            item.since,
            item.until,
            created_at,
        ],
    )?;
    Ok(SavedInvestigation {
        id: item.id.clone(),
        title: item.title.clone(),
        prompt: item.prompt.clone(),
        host: item.host.clone(),
        since: item.since.clone(),
        until: item.until.clone(),
        created_at,
    })
}

pub fn delete_saved_investigation(pool: &DbPool, id: &str) -> Result<bool> {
    let conn = crate::db::write_conn(pool)?;
    let changed = conn.execute("DELETE FROM saved_investigations WHERE id = ?1", [id])?;
    Ok(changed > 0)
}

fn map_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SavedInvestigation> {
    Ok(SavedInvestigation {
        id: row.get(0)?,
        title: row.get(1)?,
        prompt: row.get(2)?,
        host: row.get(3)?,
        since: row.get(4)?,
        until: row.get(5)?,
        created_at: row.get(6)?,
    })
}
