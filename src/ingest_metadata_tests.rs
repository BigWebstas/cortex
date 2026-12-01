use super::*;

#[test]
fn redacts_sensitive_keys_and_truncates_long_strings() {
    let value = attrs_to_metadata_object([
        ("Authorization", Value::String("Bearer secret".into())),
        (
            "normal",
            Value::String("x".repeat(MAX_METADATA_STRING_CHARS + 5)),
        ),
    ]);

    assert_eq!(value["Authorization"], REDACTED);
    assert!(
        value["normal"]
            .as_str()
            .unwrap()
            .ends_with("...[truncated]")
    );
}

#[test]
fn redacts_sensitive_keys_before_key_truncation() {
    let long_sensitive_key = format!("{}token", "x".repeat(MAX_METADATA_KEY_CHARS + 20));
    let stored_key = truncate_chars(&long_sensitive_key, MAX_METADATA_KEY_CHARS);
    let value =
        attrs_to_metadata_object([(long_sensitive_key.as_str(), Value::String("secret".into()))]);

    assert_eq!(value[stored_key], REDACTED);
}

#[test]
fn caps_object_field_count() {
    let attrs = (0..(MAX_METADATA_OBJECT_FIELDS + 2))
        .map(|idx| (format!("key-{idx}"), Value::String("value".into())))
        .collect::<Vec<_>>();
    let value = attrs_to_metadata_object(
        attrs
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone())),
    );

    assert_eq!(value["_omitted_fields"], 3);
    assert_eq!(value.as_object().unwrap().len(), MAX_METADATA_OBJECT_FIELDS);
}

#[test]
fn custom_object_field_limit_is_honored() {
    let attrs = (0..5)
        .map(|idx| (format!("key-{idx}"), Value::String("value".into())))
        .collect::<Vec<_>>();
    let value = attrs_to_metadata_object_with_limit(
        attrs
            .iter()
            .map(|(key, value)| (key.as_str(), value.clone())),
        3,
    );

    assert_eq!(value["_omitted_fields"], 3);
    assert_eq!(value.as_object().unwrap().len(), 3);
}

#[test]
fn bounded_metadata_remains_valid_json_when_payload_is_too_large() {
    let value = serde_json::json!({
        "source_type": "otlp",
        "huge": vec!["x".repeat(MAX_METADATA_STRING_CHARS + 20); MAX_METADATA_OBJECT_FIELDS],
    });
    let encoded = bounded_metadata_json(value);
    let parsed: Value = serde_json::from_str(&encoded).unwrap();

    assert_eq!(parsed["source_type"], "otlp");
    assert!(parsed["metadata_truncated"].as_bool().unwrap());
}

#[test]
fn keeps_numeric_llm_token_counts_only() {
    let value = attrs_to_metadata_object([
        ("input_tokens", Value::from(120)),
        ("cache_read_tokens", Value::String("5000".into())),
        ("gen_ai.usage.output.tokens", Value::from(7)),
        ("prompt_token_count", Value::from(3)),
        ("access_token", Value::from(12345)),
        ("api_token", Value::String("12345".into())),
        ("refresh_tokens", Value::String("abc123".into())),
        ("secret_tokens", Value::from(1)),
        ("auth_tokens", Value::from(-1)),
        ("session_tokens", Value::String("1234567890123456".into())),
    ]);

    assert_eq!(value["input_tokens"], 120);
    assert_eq!(value["cache_read_tokens"], "5000");
    assert_eq!(value["gen_ai.usage.output.tokens"], 7);
    assert_eq!(value["prompt_token_count"], 3);
    for key in [
        "access_token",
        "api_token",
        "refresh_tokens",
        "secret_tokens",
        "auth_tokens",
        "session_tokens",
    ] {
        assert_eq!(value[key], REDACTED, "{key}");
    }
}
