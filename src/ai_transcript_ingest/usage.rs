//! Token counts a forwarder may attach to a transcript record.

use super::*;

/// Far above any single model call; rejects counts that cannot be real.
const MAX_USAGE_TOKENS: u64 = 1_000_000_000_000;

/// Token counts only; no prompt or response content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ForwardedUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub model: Option<String>,
}

/// Usage is accepted only from providers whose transcripts carry counts, and
/// only as plausible numbers; the model name is treated like any identifier.
pub(super) fn scrub_usage(envelope: &mut EvidenceEnvelope) -> Result<(), &'static str> {
    let Some(usage) = &mut envelope.usage else {
        return Ok(());
    };
    if envelope.source.provider != crate::db::ANTIGRAVITY {
        return Err("unsupported_provider_event_lane");
    }
    if [
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_read_tokens,
    ]
    .iter()
    .any(|count| *count > MAX_USAGE_TOKENS)
    {
        return Err("invalid_forwarded_usage");
    }
    usage.model = usage
        .model
        .as_deref()
        .map(safe_identifier)
        .filter(|model| !model.trim().is_empty());
    Ok(())
}
