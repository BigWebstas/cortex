//! Per-action exact JSON Schema branch generation for `cortex` MCP tool definitions.

use serde_json::{Map, Value, json};

use super::{actions, agent_observatory_schema, artifact_evidence_schema};

pub(super) fn attach_action_contracts(tool: &mut Value) {
    let input_schema = tool
        .get_mut("inputSchema")
        .and_then(Value::as_object_mut)
        .expect("cortex tool inputSchema must be an object");
    let properties = input_schema
        .get("properties")
        .and_then(Value::as_object)
        .expect("cortex tool properties must be an object")
        .clone();

    let mut branches = Vec::new();
    let mut legacy_actions = Vec::new();
    for spec in actions::ACTION_SPECS {
        match spec.input_contract {
            actions::ActionInputContract::LegacyFlat => legacy_actions.push(spec.name),
            actions::ActionInputContract::Exact { allowed, required } => {
                branches.push(exact_action_schema(
                    spec.name,
                    allowed,
                    required,
                    &properties,
                ));
            }
        }
    }
    if !legacy_actions.is_empty() {
        branches.push(json!({
            "type": "object",
            "properties": {
                "action": {
                    "type": "string",
                    "enum": legacy_actions
                }
            },
            "required": ["action"]
        }));
    }

    input_schema.insert("oneOf".to_string(), Value::Array(branches));
}

fn exact_action_schema(
    action: &str,
    allowed: &[&str],
    required: &[&str],
    root_properties: &Map<String, Value>,
) -> Value {
    let mut properties = Map::new();
    properties.insert("action".to_string(), json!({ "const": action }));
    for field in allowed {
        let property = agent_observatory_schema::exact_property_schema(action, field)
            .or_else(|| root_properties.get(*field).cloned())
            .or_else(|| artifact_evidence_schema::exact_property_schema(field))
            .unwrap_or_else(|| panic!("exact action contract references unknown field: {field}"));
        properties.insert((*field).to_string(), property);
    }

    let mut required_fields = vec![Value::String("action".to_string())];
    required_fields.extend(
        required
            .iter()
            .map(|field| Value::String((*field).to_string())),
    );

    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": properties,
        "required": required_fields
    })
}
