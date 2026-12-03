//! One-time resend of Antigravity transcripts that were forwarded before their
//! token counts were included.
//!
//! The server recognises each record by its receipt, so the resend adds the
//! counts to existing rows and creates nothing twice.

use super::*;

/// Forget how far every Antigravity transcript was forwarded, once, so the next
/// scans send them again. Returns how many files were rewound.
pub(super) fn replay_antigravity_once(checkpoint: &mut Checkpoint) -> usize {
    if checkpoint.antigravity_usage_replayed {
        return 0;
    }
    checkpoint.antigravity_usage_replayed = true;
    let is_antigravity = |key: &String| {
        matches!(
            forward_source_kind(Path::new(key)),
            scanner::SourceKind::AntigravityDesktop | scanner::SourceKind::AntigravityCli
        )
    };
    let keys: Vec<String> = checkpoint
        .files
        .keys()
        .chain(checkpoint.fingerprints.keys())
        .chain(checkpoint.jsonl_positions.keys())
        .filter(|key| is_antigravity(key))
        .cloned()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    for key in &keys {
        checkpoint.files.remove(key);
        checkpoint.fingerprints.remove(key);
        checkpoint.jsonl_positions.remove(key);
    }
    keys.len()
}

#[cfg(test)]
#[path = "ai_transcript_usage_replay_tests.rs"]
mod tests;
