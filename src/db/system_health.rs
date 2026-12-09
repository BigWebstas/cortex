//! Database queries for the System Health surface:
//! - Fleet health with agent versions, spool depth, and per-host free disk space.
//! - Explicit forwarding gaps and silent streams.
//! - Provider × host source coverage matrix using the canonical provider registry.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::scanner::providers::{self, Provider};

use super::heartbeat::{DISK_PRESSURE_SQL_FILTER, HeartbeatLatestEntry};
use super::pool::DbPool;

const STALE_COVERAGE_HOURS: i64 = 24;
const SILENT_STREAM_THRESHOLD_SECS: i64 = 3_600;
const SILENT_STREAM_FORGET_SECS: i64 = 14 * 86_400;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HostDiskMount {
    pub mountpoint: String,
    pub filesystem: Option<String>,
    pub total_bytes: Option<u64>,
    pub available_bytes: Option<u64>,
    pub used_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FleetHostHealthRow {
    pub hostname: String,
    pub host_id: Option<String>,
    /// `"ok" | "pressure" | "partial" | "late" | "unknown"`
    pub status: String,
    pub pressure: Vec<String>,
    pub last_heartbeat_at: Option<String>,
    pub last_received_at: Option<String>,
    pub last_log_at: Option<String>,
    /// `None` renders as "Unknown" in the UI — never coerced to a blank or zero.
    pub agent_version: Option<String>,
    pub os: Option<String>,
    pub architecture: Option<String>,
    /// Reported agent spool / retry backlog depth. `None` means unknown/unreported,
    /// explicitly distinct from `Some(0)`.
    pub spool_depth: Option<i64>,
    pub disks: Vec<HostDiskMount>,
    pub lowest_free_disk_bytes: Option<u64>,
    pub max_disk_used_percent: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExplicitIngestGap {
    pub hostname: String,
    pub observed_at: String,
    pub received_at: String,
    pub reason_code: String,
    pub from_sequence: Option<i64>,
    pub to_sequence: Option<i64>,
    pub dropped_count: Option<i64>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SilentStreamRow {
    pub hostname: String,
    pub source_kind: String,
    pub last_seen_at: String,
    pub age_secs: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCoverageProvider {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCoverageCell {
    pub provider: String,
    /// `"observed" | "stale" | "unknown"` — unknown is NEVER zero events.
    pub coverage: String,
    pub last_seen_at: Option<String>,
    /// Only `Some` when delivery has actually been observed.
    pub observed_events: Option<i64>,
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCoverageHostRow {
    pub hostname: String,
    pub cells: Vec<SourceCoverageCell>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceCoverageMatrix {
    pub providers: Vec<SourceCoverageProvider>,
    pub rows: Vec<SourceCoverageHostRow>,
}

struct LatestHeartbeatFull {
    entry: HeartbeatLatestEntry,
    agent_version: Option<String>,
    os: Option<String>,
    architecture: Option<String>,
}

pub fn query_fleet_health(pool: &DbPool) -> Result<Vec<FleetHostHealthRow>> {
    let conn = pool.get()?;
    let mut hb_stmt = conn.prepare(
        "SELECT host_id, heartbeat_id, hostname, sampled_at, received_at,
                partial, agent_version, os, architecture, metadata_json
         FROM host_heartbeats_latest
         ORDER BY hostname ASC",
    )?;
    let heartbeats: Vec<LatestHeartbeatFull> = hb_stmt
        .query_map([], |row| {
            let version: Option<String> = row.get(6)?;
            let os: Option<String> = row.get(7)?;
            let arch: Option<String> = row.get(8)?;
            Ok(LatestHeartbeatFull {
                entry: HeartbeatLatestEntry {
                    host_id: row.get(0)?,
                    heartbeat_id: row.get(1)?,
                    hostname: row.get(2)?,
                    sampled_at: row.get(3)?,
                    received_at: row.get(4)?,
                    partial: row.get::<_, i64>(5)? != 0,
                    metadata_json: row.get(9)?,
                },
                agent_version: version.filter(|s| !s.trim().is_empty()),
                os: os.filter(|s| !s.trim().is_empty()),
                architecture: arch.filter(|s| !s.trim().is_empty()),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let hb_ids: Vec<i64> = heartbeats.iter().map(|h| h.entry.heartbeat_id).collect();
    let metrics_map = super::heartbeat::heartbeat_metric_snapshot_batch(pool, &hb_ids)?;
    let disks_map = query_latest_disks(&conn, &hb_ids)?;
    let log_hosts = query_log_hosts_last_seen(&conn)?;

    let mut rows_by_host: BTreeMap<String, FleetHostHealthRow> = BTreeMap::new();
    for hb in heartbeats {
        let metrics = metrics_map
            .get(&hb.entry.heartbeat_id)
            .cloned()
            .unwrap_or_default();
        let flags = crate::app::heartbeat_flags::from_latest_and_metrics(&hb.entry, &metrics);
        let pressure = crate::app::heartbeat_flags::pressure_names(&flags);
        let status = crate::app::heartbeat_flags::host_status_label(&flags).to_string();
        let spool_depth = extract_spool_depth(hb.entry.metadata_json.as_deref());
        let disks = disks_map
            .get(&hb.entry.heartbeat_id)
            .cloned()
            .unwrap_or_default();
        let lowest_free_disk_bytes = disks.iter().filter_map(|d| d.available_bytes).min();
        let max_disk_used_percent = disks
            .iter()
            .filter_map(|d| d.used_percent)
            .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |m| m.max(v))));
        let last_log_at = log_hosts.get(&hb.entry.hostname).cloned();

        rows_by_host.insert(
            hb.entry.hostname.clone(),
            FleetHostHealthRow {
                hostname: hb.entry.hostname,
                host_id: Some(hb.entry.host_id),
                status,
                pressure,
                last_heartbeat_at: Some(hb.entry.sampled_at),
                last_received_at: Some(hb.entry.received_at),
                last_log_at,
                agent_version: hb.agent_version,
                os: hb.os,
                architecture: hb.architecture,
                spool_depth,
                disks,
                lowest_free_disk_bytes,
                max_disk_used_percent,
            },
        );
    }

    // Include log-only hosts with unknown agent/disk/spool coverage so operators
    // can distinguish "no agent reporting" from "healthy with 0 spool".
    for (hostname, last_seen) in log_hosts {
        if rows_by_host.contains_key(&hostname) || hostname.starts_with("agent-") {
            continue;
        }
        rows_by_host.insert(
            hostname.clone(),
            FleetHostHealthRow {
                hostname,
                host_id: None,
                status: "unknown".to_string(),
                pressure: Vec::new(),
                last_heartbeat_at: None,
                last_received_at: None,
                last_log_at: Some(last_seen),
                agent_version: None,
                os: None,
                architecture: None,
                spool_depth: None,
                disks: Vec::new(),
                lowest_free_disk_bytes: None,
                max_disk_used_percent: None,
            },
        );
    }

    let mut rows: Vec<FleetHostHealthRow> = rows_by_host.into_values().collect();
    let rank = |status: &str| match status {
        "late" => 0,
        "pressure" => 1,
        "partial" => 2,
        "unknown" => 3,
        _ => 4,
    };
    rows.sort_by(|a, b| {
        rank(a.status.as_str())
            .cmp(&rank(b.status.as_str()))
            .then_with(|| a.hostname.cmp(&b.hostname))
    });
    Ok(rows)
}

fn query_latest_disks(
    conn: &rusqlite::Connection,
    hb_ids: &[i64],
) -> Result<HashMap<i64, Vec<HostDiskMount>>> {
    if hb_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = hb_ids
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(",");
    let sql = format!(
        "SELECT heartbeat_id, mountpoint, filesystem, total_bytes, available_bytes, used_percent
         FROM heartbeat_disks
         WHERE heartbeat_id IN ({placeholders}) AND {DISK_PRESSURE_SQL_FILTER}
         ORDER BY available_bytes ASC, mountpoint ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |row| {
        let total: Option<i64> = row.get(3)?;
        let avail: Option<i64> = row.get(4)?;
        Ok((
            row.get::<_, i64>(0)?,
            HostDiskMount {
                mountpoint: row.get(1)?,
                filesystem: row.get(2)?,
                total_bytes: total.and_then(|v| u64::try_from(v).ok()),
                available_bytes: avail.and_then(|v| u64::try_from(v).ok()),
                used_percent: row.get(5)?,
            },
        ))
    })?;
    let mut map: HashMap<i64, Vec<HostDiskMount>> = HashMap::new();
    for item in rows {
        let (hb_id, mount) = item?;
        map.entry(hb_id).or_default().push(mount);
    }
    Ok(map)
}

fn query_log_hosts_last_seen(conn: &rusqlite::Connection) -> Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT hostname, last_seen FROM hosts WHERE hostname != ''")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows.into_iter().collect())
}

fn extract_spool_depth(metadata_json: Option<&str>) -> Option<i64> {
    let value: serde_json::Value = serde_json::from_str(metadata_json?).ok()?;
    let agent = value.get("agent")?;
    agent
        .get("spool_depth")
        .and_then(serde_json::Value::as_i64)
        .or_else(|| {
            agent
                .get("retry_backlog")
                .and_then(serde_json::Value::as_i64)
        })
}

pub fn query_explicit_gaps(pool: &DbPool, limit: usize) -> Result<Vec<ExplicitIngestGap>> {
    let conn = pool.get()?;
    let cap = limit.clamp(1, 200) as i64;
    let mut stmt = conn.prepare(
        "SELECT hostname, timestamp, received_at, message, metadata_json
         FROM logs
         WHERE json_extract(metadata_json, '$.source_kind') = 'syslog-forward-gap'
            OR app_name = 'cortex-agent-forward'
         ORDER BY received_at DESC, id DESC
         LIMIT ?1",
    )?;
    let rows = stmt
        .query_map([cap], |row| {
            let hostname: String = row.get(0)?;
            let timestamp: String = row.get(1)?;
            let received_at: String = row.get(2)?;
            let message: String = row.get(3)?;
            let meta_raw: Option<String> = row.get(4)?;
            let meta = meta_raw
                .as_deref()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
            let reason_code = meta
                .as_ref()
                .and_then(|v| v.get("reason_code"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let from_seq = meta
                .as_ref()
                .and_then(|v| v.get("from_sequence"))
                .and_then(serde_json::Value::as_i64);
            let to_seq = meta
                .as_ref()
                .and_then(|v| v.get("to_sequence"))
                .and_then(serde_json::Value::as_i64);
            let dropped_count = from_seq
                .zip(to_seq)
                .map(|(from, to)| to.saturating_sub(from).saturating_add(1));
            Ok(ExplicitIngestGap {
                hostname,
                observed_at: timestamp,
                received_at,
                reason_code,
                from_sequence: from_seq,
                to_sequence: to_seq,
                dropped_count,
                message,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn query_silent_streams(pool: &DbPool, limit: usize) -> Result<Vec<SilentStreamRow>> {
    let conn = pool.get()?;
    let cap = limit.clamp(1, 100) as i64;
    let age_expr = "CAST(strftime('%s','now') AS INTEGER) - \
                    CAST(strftime('%s', last_seen_at) AS INTEGER)";
    let sql = format!(
        "SELECT hostname, source_kind, last_seen_at, {age_expr} AS age_secs
         FROM stream_last_seen
         WHERE ({age_expr}) > ?1 AND ({age_expr}) < ?2
         ORDER BY age_secs DESC, hostname ASC
         LIMIT ?3"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt
        .query_map(
            params![SILENT_STREAM_THRESHOLD_SECS, SILENT_STREAM_FORGET_SECS, cap],
            |row| {
                Ok(SilentStreamRow {
                    hostname: row.get(0)?,
                    source_kind: row.get(1)?,
                    last_seen_at: row.get(2)?,
                    age_secs: row.get::<_, i64>(3)?.max(0) as u64,
                })
            },
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

#[derive(Default)]
struct ObservedCell {
    last_seen: Option<String>,
    events: i64,
    sources: BTreeSet<String>,
}

pub fn query_source_coverage_matrix(pool: &DbPool) -> Result<SourceCoverageMatrix> {
    let conn = pool.get()?;
    let defs = providers::definitions();
    let provider_list: Vec<SourceCoverageProvider> = defs
        .iter()
        .map(|def| SourceCoverageProvider {
            id: def.canonical_name.to_string(),
            label: provider_display_label(def.provider).to_string(),
        })
        .collect();

    let mut all_hosts: BTreeSet<String> = BTreeSet::new();
    for host in query_known_hostnames(&conn)? {
        all_hosts.insert(host);
    }

    let mut observed: HashMap<(String, String), ObservedCell> = HashMap::new();

    // 1. Transcripts / AI logs observed in `logs`.
    {
        let mut stmt = conn.prepare(
            "SELECT hostname, ai_tool, COUNT(*), MAX(received_at)
             FROM logs
             WHERE ai_tool IS NOT NULL AND ai_tool != '' AND hostname != ''
             GROUP BY hostname, ai_tool",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;
        for row in rows {
            let (host, tool, count, last_seen) = row?;
            let Some(provider) = Provider::from_alias(&tool) else {
                continue;
            };
            all_hosts.insert(host.clone());
            let cell = observed
                .entry((host, provider.canonical_name().to_string()))
                .or_default();
            cell.events += count;
            cell.sources.insert("transcript".to_string());
            update_max_ts(&mut cell.last_seen, last_seen);
        }
    }

    // 2. Claude Code OTLP usage metrics in `otel_metric_points`.
    {
        let mut stmt = conn.prepare(
            "SELECT hostname, COUNT(*), MAX(received_at)
             FROM otel_metric_points
             WHERE metric_name LIKE 'claude_code.%' AND hostname != ''
             GROUP BY hostname",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (host, count, last_seen) = row?;
            all_hosts.insert(host.clone());
            let cell = observed
                .entry((host, Provider::Claude.canonical_name().to_string()))
                .or_default();
            cell.events += count;
            cell.sources.insert("otlp".to_string());
            update_max_ts(&mut cell.last_seen, last_seen);
        }
    }

    let stale_cutoff = Utc::now() - Duration::hours(STALE_COVERAGE_HOURS);
    let rows = all_hosts
        .into_iter()
        .map(|hostname| {
            let cells = defs
                .iter()
                .map(|def| {
                    let key = (hostname.clone(), def.canonical_name.to_string());
                    match observed.get(&key) {
                        Some(obs) if obs.events > 0 => {
                            let is_stale = obs
                                .last_seen
                                .as_deref()
                                .and_then(|ts| DateTime::parse_from_rfc3339(ts).ok())
                                .is_some_and(|dt| dt.with_timezone(&Utc) < stale_cutoff);
                            SourceCoverageCell {
                                provider: def.canonical_name.to_string(),
                                coverage: if is_stale { "stale" } else { "observed" }.to_string(),
                                last_seen_at: obs.last_seen.clone(),
                                observed_events: Some(obs.events),
                                sources: obs.sources.iter().cloned().collect(),
                            }
                        }
                        _ => SourceCoverageCell {
                            provider: def.canonical_name.to_string(),
                            coverage: "unknown".to_string(),
                            last_seen_at: None,
                            observed_events: None,
                            sources: Vec::new(),
                        },
                    }
                })
                .collect();
            SourceCoverageHostRow { hostname, cells }
        })
        .collect();

    Ok(SourceCoverageMatrix {
        providers: provider_list,
        rows,
    })
}

fn query_known_hostnames(conn: &rusqlite::Connection) -> Result<Vec<String>> {
    let mut hosts = BTreeSet::new();
    let mut hb =
        conn.prepare("SELECT hostname FROM host_heartbeats_latest WHERE hostname != ''")?;
    for h in hb.query_map([], |r| r.get::<_, String>(0))?.flatten() {
        hosts.insert(h);
    }
    let mut log_hosts = conn.prepare("SELECT hostname FROM hosts WHERE hostname != ''")?;
    for h in log_hosts
        .query_map([], |r| r.get::<_, String>(0))?
        .flatten()
    {
        if !h.starts_with("agent-") {
            hosts.insert(h);
        }
    }
    Ok(hosts.into_iter().collect())
}

fn update_max_ts(slot: &mut Option<String>, candidate: String) {
    if slot.as_ref().is_none_or(|current| candidate > *current) {
        *slot = Some(candidate);
    }
}

fn provider_display_label(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Gemini => "Gemini",
        Provider::Antigravity => "Antigravity",
    }
}
