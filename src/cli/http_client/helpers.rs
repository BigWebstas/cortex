//! Token resolution and error-formatting helpers extracted from `http_client.rs`.

use anyhow::{Result, anyhow, bail};
use url::Url;

use crate::env;

use super::{BODY_PREVIEW_BYTES, CONNECT_TIMEOUT, REQUEST_TIMEOUT};

/// Resolve CLI token flag > `CORTEX_API_TOKEN` env. NO `.env` file tier.
/// Fails closed with a multi-host-friendly error message that warns against
/// shell-history leaks (security #36 + locked decision).
pub(crate) fn resolve_token(token_override: Option<String>) -> Result<String> {
    if let Some(t) = token_override.filter(|s| !s.trim().is_empty()) {
        return Ok(t);
    }
    if let Ok(t) = env::var("CORTEX_API_TOKEN")
        && !t.trim().is_empty()
    {
        return Ok(t);
    }
    bail!(
        "CORTEX_API_TOKEN not set in environment. \
         Run 'cortex setup repair' on this host, \
         or copy from another host's ~/.cortex/.env. \
         Or use the token flag. \
         Do NOT export credential values in an interactive shell (history leak); \
         use a file source instead."
    );
}

/// Map a transport-layer `reqwest::Error` from `Client::send()` into a
/// human-friendly anyhow::Error. Connect failures are the common case for a
/// container that hasn't started yet; surface them with the configured base
/// URL so users know what address the CLI tried.
pub(super) fn map_send_error(err: reqwest::Error, base_url: &Url) -> anyhow::Error {
    if err.is_connect() {
        return anyhow!(
            "cannot connect to cortex at {base_url} — DNS or TCP connection failed within {}s",
            CONNECT_TIMEOUT.as_secs()
        );
    }
    if err.is_timeout() {
        return anyhow!(
            "request to cortex at {base_url} timed out (request deadline {}s exceeded)",
            REQUEST_TIMEOUT.as_secs()
        );
    }
    anyhow!("transport error talking to {base_url}: {err}")
}

/// Return a UTF-8-lossy preview of the first [`BODY_PREVIEW_BYTES`] bytes
/// of `body`, with bytes beyond the cap omitted.
pub(super) fn preview_body(body: &[u8]) -> String {
    let cut = BODY_PREVIEW_BYTES.min(body.len());
    String::from_utf8_lossy(&body[..cut]).to_string()
}
