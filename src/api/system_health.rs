//! REST routes for System Health and pattern-based error acknowledgement/snoozing.

use std::net::SocketAddr;

use axum::{
    Json, Router,
    extract::{ConnectInfo, Extension, State},
    http::HeaderMap,
    response::IntoResponse,
};
use lab_auth::AuthContext;

use super::{ApiState, require_api_admin_token, respond};
use crate::app::{AckPatternRequest, RequestActor};
use crate::surfaces::{get, post};

pub fn routes() -> Router<ApiState> {
    use crate::surfaces::ContractRouterExt as _;
    Router::new()
        .contract_route("GET /api/system-health", get(system_health))
        .contract_route("POST /api/errors/ack-pattern", post(ack_error_pattern))
}

async fn system_health(State(state): State<ApiState>) -> impl IntoResponse {
    respond(state.service.system_health().await)
}

async fn ack_error_pattern(
    State(state): State<ApiState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    auth: Option<Extension<AuthContext>>,
    Json(req): Json<AckPatternRequest>,
) -> impl IntoResponse {
    if let Some(resp) = require_api_admin_token(&state, &headers) {
        return resp;
    }
    tracing::warn!(
        caller_ip = %peer.ip(),
        pattern = ?req.pattern,
        hashes = req.signature_hashes.len(),
        snooze_minutes = ?req.snooze_minutes,
        "admin: ack_error_pattern invoked"
    );
    let actor = match auth {
        Some(Extension(ctx)) => {
            let display = ctx
                .email
                .as_deref()
                .filter(|v| !v.is_empty())
                .unwrap_or(ctx.sub.as_str());
            if display.is_empty() {
                RequestActor::api()
            } else {
                RequestActor::new("api", display)
            }
        }
        None => RequestActor::api(),
    };
    respond(state.service.ack_error_pattern(req, actor).await)
}

#[cfg(test)]
#[path = "system_health_tests.rs"]
mod tests;
