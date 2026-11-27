//! Agent Observatory status and admin reconcile/backfill routes.

use std::net::SocketAddr;

use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, Query, State, rejection::JsonRejection},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;

use super::{ApiState, require_api_admin_token};
use crate::agent_observatory::ops::{BackfillRequest, ReconcileRequest};
use crate::app::{ServiceError, ServiceResult};
use crate::surfaces::{get, post};

pub(super) fn routes() -> Router<ApiState> {
    use crate::surfaces::ContractRouterExt as _;
    Router::new()
        .contract_route("GET /api/agent-observatory/status", get(status))
        .contract_route("POST /api/agent-observatory/reconcile", post(reconcile))
        .contract_route("POST /api/agent-observatory/backfill", post(start_backfill))
        .contract_routes(
            &[
                "GET /api/agent-observatory/backfill/{job_id}",
                "DELETE /api/agent-observatory/backfill/{job_id}",
            ],
            get(get_backfill).delete(cancel_backfill),
        )
        .contract_route(
            "POST /api/agent-observatory/backfill/{job_id}/restart",
            post(restart_backfill),
        )
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoQuery {}

fn ops_error(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({ "error": code, "message": message }))).into_response()
}

fn require_observatory_admin(state: &ApiState, headers: &HeaderMap) -> Option<Response> {
    require_api_admin_token(state, headers).map(|_| {
        ops_error(
            StatusCode::FORBIDDEN,
            "admin_required",
            "X-Cortex-Admin-Token required for Agent Observatory admin operations",
        )
    })
}

fn ops_respond<T: serde::Serialize>(ok_status: StatusCode, result: ServiceResult<T>) -> Response {
    match result {
        Ok(value) => (ok_status, Json(value)).into_response(),
        Err(ServiceError::InvalidInput(code)) => {
            ops_error(StatusCode::BAD_REQUEST, &code, "invalid request parameters")
        }
        Err(ServiceError::NotFound(code)) => {
            ops_error(StatusCode::NOT_FOUND, &code, "requested resource not found")
        }
        Err(ServiceError::Conflict(code)) => {
            ops_error(StatusCode::CONFLICT, &code, "operation conflict")
        }
        Err(ServiceError::Busy(code)) => {
            ops_error(StatusCode::SERVICE_UNAVAILABLE, &code, "service busy")
        }
        Err(error) => {
            tracing::error!(%error, "Agent Observatory operation failed");
            ops_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal_error",
                "internal server error",
            )
        }
    }
}

fn parse_job_id(raw: &str) -> Result<i64, Response> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ops_error(
            StatusCode::BAD_REQUEST,
            "invalid_query",
            "job_id must be a positive decimal integer",
        ));
    }
    trimmed
        .parse::<i64>()
        .ok()
        .filter(|id| *id > 0)
        .ok_or_else(|| {
            ops_error(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "job_id must be a positive decimal integer",
            )
        })
}

async fn status(State(state): State<ApiState>, Query(NoQuery {}): Query<NoQuery>) -> Response {
    let result = state
        .service
        .observatory_status(&state.observatory_config, state.observatory_stream.status())
        .await;
    ops_respond(StatusCode::OK, result)
}

async fn reconcile(
    State(state): State<ApiState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    payload: Result<Json<ReconcileRequest>, JsonRejection>,
) -> Response {
    if let Some(resp) = require_observatory_admin(&state, &headers) {
        return resp;
    }
    let Json(req) = match payload {
        Ok(req) => req,
        Err(_) => {
            return ops_error(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "invalid reconcile request body",
            );
        }
    };
    let dry_run = req.dry_run;
    let result = state
        .observatory_ops
        .start_reconcile(&state.service, state.observatory_config.git.clone(), req)
        .await;
    match &result {
        Ok(job) => tracing::warn!(
            caller_ip = %peer.ip(),
            job_id = %job.job_id,
            dry_run,
            "admin: agent_observatory reconcile accepted"
        ),
        Err(error) => tracing::warn!(
            caller_ip = %peer.ip(),
            %error,
            dry_run,
            "admin: agent_observatory reconcile rejected"
        ),
    }
    ops_respond(StatusCode::ACCEPTED, result)
}

async fn start_backfill(
    State(state): State<ApiState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    payload: Result<Json<BackfillRequest>, JsonRejection>,
) -> Response {
    if let Some(resp) = require_observatory_admin(&state, &headers) {
        return resp;
    }
    let Json(req) = match payload {
        Ok(req) => req,
        Err(_) => {
            return ops_error(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "invalid backfill request body",
            );
        }
    };
    let source = req.source;
    let dry_run = req.dry_run;
    let result = state
        .observatory_ops
        .start_backfill(&state.service, req, None)
        .await;
    match &result {
        Ok(job) => tracing::warn!(
            caller_ip = %peer.ip(),
            job_id = %job.job_id,
            ?source,
            dry_run,
            "admin: agent_observatory backfill accepted"
        ),
        Err(error) => tracing::warn!(
            caller_ip = %peer.ip(),
            ?source,
            dry_run,
            %error,
            "admin: agent_observatory backfill rejected"
        ),
    }
    ops_respond(StatusCode::ACCEPTED, result)
}

async fn get_backfill(
    State(state): State<ApiState>,
    headers: HeaderMap,
    Path(raw_job_id): Path<String>,
    Query(NoQuery {}): Query<NoQuery>,
) -> Response {
    if let Some(resp) = require_observatory_admin(&state, &headers) {
        return resp;
    }
    let job_id = match parse_job_id(&raw_job_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let result = state
        .observatory_ops
        .get_backfill(&state.service, job_id)
        .await;
    ops_respond(StatusCode::OK, result)
}

async fn cancel_backfill(
    State(state): State<ApiState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(raw_job_id): Path<String>,
    Query(NoQuery {}): Query<NoQuery>,
) -> Response {
    if let Some(resp) = require_observatory_admin(&state, &headers) {
        return resp;
    }
    let job_id = match parse_job_id(&raw_job_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let result = state
        .observatory_ops
        .cancel_backfill(&state.service, job_id)
        .await;
    tracing::warn!(
        caller_ip = %peer.ip(),
        job_id,
        ok = result.is_ok(),
        "admin: agent_observatory backfill cancel requested"
    );
    ops_respond(StatusCode::ACCEPTED, result)
}

async fn restart_backfill(
    State(state): State<ApiState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(raw_job_id): Path<String>,
    Query(NoQuery {}): Query<NoQuery>,
) -> Response {
    if let Some(resp) = require_observatory_admin(&state, &headers) {
        return resp;
    }
    let job_id = match parse_job_id(&raw_job_id) {
        Ok(id) => id,
        Err(resp) => return resp,
    };
    let result = state
        .observatory_ops
        .restart_backfill(&state.service, job_id)
        .await;
    tracing::warn!(
        caller_ip = %peer.ip(),
        restart_of = job_id,
        ok = result.is_ok(),
        "admin: agent_observatory backfill restart requested"
    );
    ops_respond(StatusCode::ACCEPTED, result)
}

#[cfg(test)]
#[path = "agent_observatory_ops_tests.rs"]
mod tests;
