//! MCP state and shared Agent Observatory stream hub accessors on [`RuntimeCore`].

use std::sync::Arc;

use crate::agent_observatory::stream::StreamHub;
use crate::mcp;

use super::RuntimeCore;

impl RuntimeCore {
    /// Shared Agent Observatory SSE stream hub used by both HTTP streaming and
    /// MCP/REST status reporting.
    pub fn observatory_stream(&self) -> StreamHub {
        self.observatory_stream.clone()
    }

    pub fn observatory_state(&self) -> (&crate::config::AgentObservatoryConfig, StreamHub) {
        (
            &self.config.agent_observatory,
            self.observatory_stream.clone(),
        )
    }

    pub fn mcp_state(&self) -> mcp::AppState {
        mcp::AppState {
            service: self.service(),
            config: self.config.mcp.clone(),
            notifications_config: self.config.notifications.clone(),
            otlp_counters: Arc::clone(&self.otlp_counters),
            auth_policy: self.auth_policy.clone(),
            observability: Arc::clone(&self.observability),
            observatory_config: self.config.agent_observatory.clone(),
            observatory_stream: self.observatory_stream.clone(),
        }
    }
}
