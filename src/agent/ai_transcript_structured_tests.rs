use super::*;

#[test]
fn antigravity_step_with_counts_reports_usage_and_model() {
    let usage = antigravity_usage(
        r#"{"step_index":4,"source":"MODEL","type":"PLANNER_RESPONSE","content":"secret text","input_tokens":14957,"cache_read_tokens":12900,"output_tokens":328,"model":"gemini-x"}"#,
    )
    .unwrap();
    assert_eq!(
        usage,
        ForwardedUsage {
            input_tokens: 14957,
            output_tokens: 328,
            cache_read_tokens: 12900,
            model: Some("gemini-x".to_string()),
        }
    );
}

#[test]
fn antigravity_step_without_counts_reports_nothing() {
    assert!(antigravity_usage(r#"{"source":"USER_EXPLICIT","content":"hi"}"#).is_none());
    assert!(antigravity_usage("not json").is_none());
    // Not non-negative integers: no counts, so no usage.
    assert!(antigravity_usage(r#"{"input_tokens":-3,"output_tokens":"9"}"#).is_none());
}

#[test]
fn missing_counts_default_to_zero_and_blank_model_is_dropped() {
    let usage = antigravity_usage(r#"{"output_tokens":5,"model":"  "}"#).unwrap();
    assert_eq!(usage.input_tokens, 0);
    assert_eq!(usage.cache_read_tokens, 0);
    assert_eq!(usage.output_tokens, 5);
    assert_eq!(usage.model, None);
}
