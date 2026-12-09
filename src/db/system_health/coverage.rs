//! Provider × host source coverage matrix queries for System Health.
//!
//! Uses materialized `ai_session_rollup` plus a bounded `id > source_max_id`
//! delta when populated, and an indexed B-tree prefix range on
//! `otel_metric_points`, so coverage stays sub-millisecond even on multi-GB DBs.

use std::collections::{BTreeSet, HashMap};

use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{Connection, OptionalExtension, Params};

use crate::scanner::providers::{self, Provider};

use super::super::pool::DbPool;
use super::{
    SourceCoverageCell, SourceCoverageHostRow, SourceCoverageMatrix, SourceCoverageProvider,
};

const STALE_COVERAGE_HOURS: i64 = 24;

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

    let mut all_hosts: BTreeSet<String> = query_known_hostnames(&conn)?.into_iter().collect();
    let mut observed: HashMap<(String, String), ObservedCell> = HashMap::new();

    // 1. Transcripts / AI logs via `ai_session_rollup` + bounded delta when populated.
    let rollup_watermark: Option<i64> = conn
        .query_row(
            "SELECT refreshed_at, COALESCE(source_max_id, 0) FROM ai_session_rollup_meta WHERE id = 1",
            [],
            |row| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
        .and_then(|(refreshed_at, max_id)| refreshed_at.map(|_| max_id));

    let mut transcript_rows = Vec::new();
    if let Some(source_max_id) = rollup_watermark {
        collect_transcript_coverage(
            &conn,
            "SELECT hostname, ai_tool, COALESCE(SUM(event_count), 0), MAX(last_seen)
             FROM ai_session_rollup
             WHERE ai_tool != '' AND hostname != ''
             GROUP BY hostname, ai_tool",
            [],
            &mut transcript_rows,
        )?;
        collect_transcript_coverage(
            &conn,
            "SELECT hostname, ai_tool, COUNT(*), MAX(received_at)
             FROM logs NOT INDEXED
             WHERE id > ?1 AND ai_tool IS NOT NULL AND ai_tool != '' AND hostname != ''
             GROUP BY hostname, ai_tool",
            [source_max_id],
            &mut transcript_rows,
        )?;
    } else {
        collect_transcript_coverage(
            &conn,
            "SELECT hostname, ai_tool, COUNT(*), MAX(received_at)
             FROM logs
             WHERE ai_tool IS NOT NULL AND ai_tool != '' AND hostname != ''
             GROUP BY hostname, ai_tool",
            [],
            &mut transcript_rows,
        )?;
    }
    for (host, tool, count, last_seen) in transcript_rows {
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

    // 2. Claude Code OTLP usage metrics (B-tree range seek on `idx_otel_metric_points_name_time`).
    {
        let mut stmt = conn.prepare(
            "SELECT hostname, COUNT(*), MAX(received_at)
             FROM otel_metric_points
             WHERE metric_name >= 'claude_code.' AND metric_name < 'claude_code/'
               AND hostname != ''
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

fn collect_transcript_coverage<P: Params>(
    conn: &Connection,
    sql: &str,
    params: P,
    out: &mut Vec<(String, String, i64, String)>,
) -> Result<()> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map(params, |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    for row in rows {
        out.push(row?);
    }
    Ok(())
}

fn query_known_hostnames(conn: &Connection) -> Result<Vec<String>> {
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
