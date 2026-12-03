use super::*;

const DESKTOP: &str =
    "/home/u/.gemini/antigravity/brain/abc-1/.system_generated/logs/transcript.jsonl";
const CLI: &str =
    "/home/u/.gemini/antigravity-cli/brain/def-2/.system_generated/logs/transcript.jsonl";
const CLAUDE: &str = "/home/u/.claude/projects/p/session.jsonl";

#[test]
fn rewinds_only_antigravity_transcripts_and_only_once() {
    let mut checkpoint = Checkpoint::default();
    for path in [DESKTOP, CLI, CLAUDE] {
        checkpoint.files.insert(path.to_string(), 10);
        checkpoint
            .fingerprints
            .insert(path.to_string(), "f".to_string());
    }
    assert_eq!(replay_antigravity_once(&mut checkpoint), 2);
    assert!(checkpoint.antigravity_usage_replayed);
    assert_eq!(
        checkpoint.files.keys().collect::<Vec<_>>(),
        [&CLAUDE.to_string()]
    );
    assert_eq!(checkpoint.fingerprints.len(), 1);

    // Progress made while resending is kept on later starts.
    checkpoint.files.insert(DESKTOP.to_string(), 5);
    assert_eq!(replay_antigravity_once(&mut checkpoint), 0);
    assert_eq!(checkpoint.files.get(DESKTOP), Some(&5));
}

#[test]
fn an_empty_checkpoint_is_marked_without_rewinding_anything() {
    let mut checkpoint = Checkpoint::default();
    assert_eq!(replay_antigravity_once(&mut checkpoint), 0);
    assert!(checkpoint.antigravity_usage_replayed);
}

#[test]
fn a_checkpoint_from_before_this_release_is_not_marked() {
    let checkpoint: Checkpoint = serde_json::from_str(r#"{"files":{}}"#).unwrap();
    assert!(!checkpoint.antigravity_usage_replayed);
}
