//! Handler-independent Agent Observatory read service.

use serde::{Deserialize, Serialize};

use super::cursor::{
    CursorDirection, CursorError, PageCursor, decode_cursor, encode_cursor, filter_fingerprint,
};
use super::{CortexService, ServiceError, ServiceResult};
use crate::db;
use crate::db::agent_observatory as ao;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pagination {
    pub limit: usize,
    pub next_cursor: Option<String>,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub pagination: Pagination,
    pub as_of: String,
    pub stream_cursor: String,
}

pub(super) fn cursor_error(error: CursorError) -> ServiceError {
    ServiceError::InvalidInput(error.to_string())
}
/// Resolve a run key or fail with `NotFound("run_not_found")` (HTTP 404).
pub(super) fn resolve_run(
    pool: &db::DbPool,
    run_key: &str,
) -> anyhow::Result<(i64, ao::RunTelemetryIdentity)> {
    ao::resolve_observatory_run(pool, run_key)?
        .ok_or_else(|| anyhow::anyhow!(ServiceError::NotFound("run_not_found".into())))
}
pub(super) fn limit(value: usize, maximum: usize) -> usize {
    value.clamp(1, maximum)
}
#[allow(clippy::too_many_arguments)]
pub(super) fn page<T>(
    mut items: Vec<T>,
    requested: usize,
    maximum: usize,
    filters: &str,
    direction: CursorDirection,
    key: impl Fn(&T) -> (String, i64),
    as_of: String,
    stream_cursor: String,
    high_water: i64,
) -> ServiceResult<Page<T>> {
    let limit = limit(requested, maximum);
    let truncated = items.len() > limit;
    if truncated {
        items.truncate(limit);
    }
    let next_cursor = if truncated {
        items
            .last()
            .map(|item| {
                let (sort, id) = key(item);
                encode_cursor(&PageCursor {
                    sort,
                    id,
                    high_water,
                    as_of: as_of.clone(),
                    direction,
                    filters: filters.to_owned(),
                })
                .map_err(cursor_error)
            })
            .transpose()?
    } else {
        None
    };
    Ok(Page {
        items,
        pagination: Pagination {
            limit,
            next_cursor,
            truncated,
        },
        as_of,
        stream_cursor,
    })
}
pub(super) fn decode(
    value: Option<&str>,
    fingerprint: &str,
    direction: CursorDirection,
) -> ServiceResult<Option<PageCursor>> {
    value
        .map(|v| decode_cursor(v, fingerprint, direction).map_err(cursor_error))
        .transpose()
}
pub(super) fn snapshot(pool: &db::DbPool, table: &str) -> anyhow::Result<(String, String, i64)> {
    let conn = pool.get()?;
    let high_water = conn.query_row(
        &format!("SELECT COALESCE(MAX(id),0) FROM {table}"),
        [],
        |r| r.get(0),
    )?;
    Ok((
        conn.query_row("SELECT strftime('%Y-%m-%dT%H:%M:%fZ','now')", [], |r| {
            r.get(0)
        })?,
        conn.query_row(
            "SELECT COALESCE(MAX(id),0) FROM agent_stream_outbox",
            [],
            |r| r.get::<_, i64>(0),
        )?
        .to_string(),
        high_water,
    ))
}

const MAX_FILTER_BYTES: usize = 512;
const MAX_FILTER_VALUES: usize = 32;
pub(super) fn validate_text(value: &Option<String>, name: &str) -> ServiceResult<()> {
    if value
        .as_ref()
        .is_some_and(|v| v.is_empty() || v.len() > MAX_FILTER_BYTES)
    {
        return Err(ServiceError::InvalidInput(format!("invalid_{name}")));
    }
    Ok(())
}
fn validate_time(value: &Option<String>, name: &str) -> ServiceResult<()> {
    validate_text(value, name)?;
    if value
        .as_ref()
        .is_some_and(|v| chrono::DateTime::parse_from_rfc3339(v).is_err())
    {
        return Err(ServiceError::InvalidInput(format!("invalid_{name}")));
    }
    Ok(())
}
fn validate_range(since: &Option<String>, until: &Option<String>) -> ServiceResult<()> {
    validate_time(since, "since")?;
    validate_time(until, "until")?;
    if let (Some(a), Some(b)) = (since, until)
        && chrono::DateTime::parse_from_rfc3339(a).unwrap()
            > chrono::DateTime::parse_from_rfc3339(b).unwrap()
    {
        return Err(ServiceError::InvalidInput("invalid_time_range".into()));
    }
    Ok(())
}
fn validate_list(values: &[String], name: &str) -> ServiceResult<()> {
    if values.len() > MAX_FILTER_VALUES
        || values
            .iter()
            .any(|v| v.is_empty() || v.len() > MAX_FILTER_BYTES)
    {
        return Err(ServiceError::InvalidInput(format!("invalid_{name}")));
    }
    Ok(())
}

impl CortexService {
    pub async fn scoped_evidence(
        &self,
        query: ao::EvidenceScopeQuery,
        after_id: i64,
        requested: usize,
    ) -> ServiceResult<ao::EvidenceScopePage> {
        validate_text(&query.branch, "branch")?;
        validate_text(&query.worktree, "worktree")?;
        validate_list(&query.kinds, "kinds")?;
        validate_range(&query.since, &query.until)?;
        if query.branch.is_none() && query.worktree.is_none() {
            return Err(ServiceError::InvalidInput(
                "branch_or_worktree_required".into(),
            ));
        }
        if after_id < 0 {
            return Err(ServiceError::InvalidInput("invalid_after_id".into()));
        }
        self.run_db("observatory.scoped_evidence", move |pool| {
            ao::scoped_evidence_events(pool, &query, after_id, limit(requested, 500))
        })
        .await
    }

    pub async fn observatory_repositories(
        &self,
        query: ao::RepositoryQuery,
        cursor: Option<String>,
        requested: usize,
    ) -> ServiceResult<Page<ao::ObservatoryRepositoryRow>> {
        validate_text(&query.host, "host")?;
        validate_text(&query.query, "query")?;
        validate_range(&query.since, &query.until)?;
        let fingerprint = filter_fingerprint(&query).map_err(cursor_error)?;
        let decoded = decode(cursor.as_deref(), &fingerprint, CursorDirection::Desc)?;
        let privacy = self.observatory_config().privacy.clone();
        self.run_db("observatory.repositories", move |pool| {
            let snap = snapshot(pool, "repositories")?;
            let high_water = decoded.as_ref().map_or(snap.2, |c| c.high_water);
            let (mut rows, meta) = (
                ao::list_observatory_repositories(
                    pool,
                    &query,
                    decoded.as_ref().map(|c| (c.sort.as_str(), c.id)),
                    limit(requested, 200) + 1,
                    high_water,
                )?,
                snap,
            );
            rows.iter_mut().for_each(|r| {
                crate::agent_observatory::privacy::apply_to_repository_row(r, &privacy)
            });
            page(
                rows,
                requested,
                200,
                &fingerprint,
                CursorDirection::Desc,
                |r| (r.last_seen_at.clone(), r.id),
                meta.0,
                meta.1,
                high_water,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))
        })
        .await
    }
    pub async fn observatory_runs(
        &self,
        query: ao::AgentRunQuery,
        cursor: Option<String>,
        requested: usize,
    ) -> ServiceResult<Page<ao::ObservatoryRunRow>> {
        validate_text(&query.branch, "branch")?;
        validate_text(&query.host, "host")?;
        validate_text(&query.query, "query")?;
        validate_list(&query.statuses, "statuses")?;
        validate_list(&query.tools, "tools")?;
        validate_range(&query.since, &query.until)?;
        if query.repository_id.is_some_and(|id| id <= 0) {
            return Err(ServiceError::InvalidInput("invalid_repository_id".into()));
        }
        if query.worktree_id.is_some_and(|id| id <= 0) {
            return Err(ServiceError::InvalidInput("invalid_worktree_id".into()));
        }
        let fingerprint = filter_fingerprint(&query).map_err(cursor_error)?;
        let decoded = decode(cursor.as_deref(), &fingerprint, CursorDirection::Desc)?;
        let privacy = self.observatory_config().privacy.clone();
        self.run_db("observatory.runs", move |pool| {
            let snap = snapshot(pool, "agent_runs")?;
            let high_water = decoded.as_ref().map_or(snap.2, |c| c.high_water);
            let (mut rows, meta) = (
                ao::list_observatory_runs(
                    pool,
                    &query,
                    decoded.as_ref().map(|c| (c.sort.as_str(), c.id)),
                    limit(requested, 200) + 1,
                    high_water,
                )?,
                snap,
            );
            rows.iter_mut()
                .for_each(|r| crate::agent_observatory::privacy::apply_to_run_row(r, &privacy));
            page(
                rows,
                requested,
                200,
                &fingerprint,
                CursorDirection::Desc,
                |r| (r.last_activity_at.clone(), r.id),
                meta.0,
                meta.1,
                high_water,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))
        })
        .await
    }

    pub async fn observatory_worktrees(
        &self,
        repository_id: i64,
        branch: Option<String>,
        dirty: Option<bool>,
        include_removed: bool,
        cursor: Option<String>,
        requested: usize,
    ) -> ServiceResult<Page<ao::ObservatoryWorktreeRow>> {
        validate_text(&branch, "branch")?;
        if repository_id <= 0 {
            return Err(ServiceError::InvalidInput("invalid_repository_id".into()));
        }
        #[derive(Serialize)]
        struct Bound<'a> {
            repository_id: i64,
            branch: &'a Option<String>,
            dirty: Option<bool>,
            include_removed: bool,
        }
        let fingerprint = filter_fingerprint(&Bound {
            repository_id,
            branch: &branch,
            dirty,
            include_removed,
        })
        .map_err(cursor_error)?;
        let decoded = decode(cursor.as_deref(), &fingerprint, CursorDirection::Desc)?;
        let privacy = self.observatory_config().privacy.clone();
        self.run_db("observatory.worktrees", move |pool| {
            let snap = snapshot(pool, "repository_worktrees")?;
            let high_water = decoded.as_ref().map_or(snap.2, |c| c.high_water);
            let mut rows = ao::list_observatory_worktrees(
                pool,
                repository_id,
                branch.as_deref(),
                dirty,
                include_removed,
                decoded.as_ref().map(|c| (c.sort.as_str(), c.id)),
                limit(requested, 200) + 1,
                high_water,
            )?;
            rows.iter_mut().for_each(|r| {
                crate::agent_observatory::privacy::apply_to_worktree_row(r, &privacy)
            });
            let meta = snap;
            page(
                rows,
                requested,
                200,
                &fingerprint,
                CursorDirection::Desc,
                |row| (row.last_seen_at.clone(), row.id),
                meta.0,
                meta.1,
                high_water,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))
        })
        .await
    }
    pub async fn observatory_events(
        &self,
        run_key: String,
        query: ao::AgentEventQuery,
        cursor: Option<String>,
        requested: usize,
        asc: bool,
    ) -> ServiceResult<Page<ao::ObservatoryEventRow>> {
        validate_list(&query.kinds, "kinds")?;
        validate_text(&query.actor_key, "actor_key")?;
        validate_text(&query.trace_id, "trace_id")?;
        validate_text(&query.query, "query")?;
        validate_range(&query.since, &query.until)?;
        if query.severity_min.is_some_and(|v| !(0..=7).contains(&v)) {
            return Err(ServiceError::InvalidInput("invalid_severity_min".into()));
        }
        if run_key.is_empty() || run_key.len() > MAX_FILTER_BYTES {
            return Err(ServiceError::InvalidInput("invalid_run_key".into()));
        }
        #[derive(Serialize)]
        struct Bound<'a> {
            run_key: &'a str,
            query: &'a ao::AgentEventQuery,
            asc: bool,
        }
        let fingerprint = filter_fingerprint(&Bound {
            run_key: &run_key,
            query: &query,
            asc,
        })
        .map_err(cursor_error)?;
        let direction = if asc {
            CursorDirection::Asc
        } else {
            CursorDirection::Desc
        };
        let decoded = decode(cursor.as_deref(), &fingerprint, direction)?;
        let privacy = self.observatory_config().privacy.clone();
        self.run_db("observatory.events", move |pool| {
            // Unknown run -> 404, same resolution as telemetry; a known run
            // with no events still falls through to an empty 200 page.
            resolve_run(pool, &run_key)?;
            let snap = snapshot(pool, "agent_run_events")?;
            let high_water = decoded.as_ref().map_or(snap.2, |c| c.high_water);
            let (mut rows, meta) = (
                ao::list_observatory_events(
                    pool,
                    &run_key,
                    &query,
                    decoded.as_ref().map(|c| (c.sort.as_str(), c.id)),
                    limit(requested, 500) + 1,
                    asc,
                    high_water,
                )?,
                snap,
            );
            rows.iter_mut()
                .for_each(|r| crate::agent_observatory::privacy::apply_to_event_row(r, &privacy));
            page(
                rows,
                requested,
                500,
                &fingerprint,
                direction,
                |r| (r.observed_at.clone(), r.id),
                meta.0,
                meta.1,
                high_water,
            )
            .map_err(|e| anyhow::anyhow!(e.to_string()))
        })
        .await
    }
}

#[cfg(test)]
#[path = "agent_observatory_tests.rs"]
mod tests;
