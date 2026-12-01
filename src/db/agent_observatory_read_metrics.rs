//! Run metric reads, including telemetry for runs created from forwarded
//! transcripts.

use anyhow::{Context, Result};
use rusqlite::{Connection, params, params_from_iter};

use super::cursor::{bounded_limit, int_cursor, push_filter};
use super::{DbPool, ObservatoryMetricRow, RunTelemetryIdentity, TelemetryQuery};
use crate::agent_observatory::identity::forwarded_provenance_id;

pub fn list_observatory_metrics(
    pool: &DbPool,
    run_id: i64,
    identity: &RunTelemetryIdentity,
    q: &TelemetryQuery,
    cursor: Option<(i64, i64)>,
    limit: usize,
    high_water: i64,
) -> Result<Vec<ObservatoryMetricRow>> {
    let conn = pool.get()?;
    let mut values = vec![
        run_id.into(),
        identity.hostname.clone().into(),
        identity.native_session_id.clone().into(),
        identity.tool.clone().into(),
        identity.provider_tool.clone().unwrap_or_default().into(),
    ];
    let mut sql="SELECT id,point_key,metric_name,description,unit,instrument_kind,start_time_unix_nano,time_unix_nano,value_json,attributes_json,exemplars_json FROM otel_metric_points WHERE (run_id=? OR (run_id IS NULL AND hostname=? AND ai_session_id=? AND (ai_tool=? OR ai_tool=?) AND (SELECT COUNT(*) FROM agent_runs ar WHERE ar.hostname=otel_metric_points.hostname AND ar.native_session_id=otel_metric_points.ai_session_id AND (ar.tool=otel_metric_points.ai_tool OR ar.provider_tool=otel_metric_points.ai_tool))=1)".to_string();
    if let Some(session) = raw_session_id(&conn, identity)? {
        sql.push_str(" OR (run_id IS NULL AND ai_session_id=? AND (ai_tool=? OR ai_tool=?))");
        values.push(session.into());
        values.push(identity.tool.clone().into());
        values.push(identity.provider_tool.clone().unwrap_or_default().into());
    }
    sql.push(')');
    push_filter(&mut sql, &mut values, "id <= ?", high_water);
    if let Some(v) = &q.metric_name {
        push_filter(&mut sql, &mut values, "metric_name=?", v.clone());
    }
    if let Some(v) = q.since_nano {
        push_filter(&mut sql, &mut values, "time_unix_nano>=?", v);
    }
    if let Some(v) = q.until_nano {
        push_filter(&mut sql, &mut values, "time_unix_nano<=?", v);
    }
    int_cursor(
        &mut sql,
        &mut values,
        ("time_unix_nano", "id"),
        cursor,
        false,
    );
    sql.push_str(" ORDER BY time_unix_nano DESC,id DESC LIMIT ?");
    values.push(((bounded_limit(limit, 500) + 1) as i64).into());
    conn.prepare(&sql)?
        .query_map(params_from_iter(values), |r| {
            Ok(ObservatoryMetricRow {
                id: r.get(0)?,
                point_key: r.get(1)?,
                metric_name: r.get(2)?,
                description: r.get(3)?,
                unit: r.get(4)?,
                instrument_kind: r.get(5)?,
                start_time_unix_nano: r.get(6)?,
                time_unix_nano: r.get(7)?,
                value_json: r.get(8)?,
                attributes_json: r.get(9)?,
                exemplars_json: r.get(10)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()
        .context("list observatory metrics")
}

/// The raw provider session ID behind a forwarded run, if telemetry holds it.
///
/// Forwarded transcript runs carry a hashed session ID and the forwarder's host
/// name, while OTLP carries the raw ID and usually no host name. The hash is an
/// exact provider identity, so hosts are not compared; a hash shared by several
/// runs is ambiguous and relates nothing.
fn raw_session_id(conn: &Connection, identity: &RunTelemetryIdentity) -> Result<Option<String>> {
    if !identity.native_session_id.starts_with("session:sha256:") {
        return Ok(None);
    }
    let provider_tool = identity.provider_tool.as_deref().unwrap_or_default();
    let runs: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_runs
          WHERE native_session_id = ?1 AND (tool = ?2 OR provider_tool = ?3)",
        params![identity.native_session_id, identity.tool, provider_tool],
        |row| row.get(0),
    )?;
    if runs != 1 {
        return Ok(None);
    }
    let mut statement = conn.prepare(
        "SELECT DISTINCT ai_session_id FROM otel_metric_points
          WHERE (ai_tool = ?1 OR ai_tool = ?2) AND ai_session_id IS NOT NULL",
    )?;
    let mut rows = statement.query(params![identity.tool, provider_tool])?;
    while let Some(row) = rows.next()? {
        let session: String = row.get(0)?;
        if forwarded_provenance_id("session", &session) == identity.native_session_id {
            return Ok(Some(session));
        }
    }
    Ok(None)
}
