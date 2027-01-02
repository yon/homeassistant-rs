use ha_automation::condition::config::{
    normalize, ConfigError, Issue, IssueCode, PathPart, Schema,
};
use ha_core::draft_input::DraftInput;
use serde_json::{json, Value};

const REFERENCE_CONFLICT: &str = "Cannot use 'for' with a state referencing an entity";

fn check(schema: Schema, source: &str) -> Result<Value, ConfigError> {
    normalize(schema, &DraftInput::from_json(source).unwrap()).map(|checked| json!(checked))
}

// These supplemental cases use the diagnostics from pinned stock Core.
#[test]
fn duration_with_a_scalar_state_reference_is_invalid_at_the_condition_root() {
    let source =
        r#"{"condition":"state","entity_id":"light.room","state":"input_boolean.house","for":1}"#;
    assert_eq!(
        check(Schema::Condition, source),
        Err(ConfigError::Invalid(vec![Issue {
            path: vec![],
            message: REFERENCE_CONFLICT.into(),
            code: None,
        }]))
    );
}

#[test]
fn duration_with_a_later_state_reference_points_to_the_original_condition() {
    let source = r#"[
        {"condition":"state","entity_id":"light.room","state":"off"},
        {"condition":"state","entity_id":"light.room","state":["on","input_number.threshold"],"for":1}
    ]"#;
    assert_eq!(
        check(Schema::Conditions, source),
        Err(ConfigError::Invalid(vec![Issue {
            path: vec![PathPart::Index(1)],
            message: REFERENCE_CONFLICT.into(),
            code: None,
        }]))
    );
}

#[test]
fn state_and_duration_field_errors_precede_the_reference_conflict() {
    let source = r#"{"condition":"state","entity_id":"light.room",
        "state":["input_boolean.house",3],"for":"nonsense"}"#;
    assert_eq!(
        check(Schema::Condition, source),
        Err(ConfigError::Invalid(vec![
            Issue {
                path: vec![PathPart::Key("state".into()), PathPart::Index(1)],
                message: "expected str".into(),
                code: Some(IssueCode::Type),
            },
            Issue {
                path: vec![PathPart::Key("for".into())],
                message: "offset nonsense should be format 'HH:MM', 'HH:MM:SS' or 'HH:MM:SS.F'"
                    .into(),
                code: None,
            },
        ]))
    );
}

#[test]
fn attribute_duration_conflict_precedes_the_reference_conflict() {
    let source = r#"{"condition":"state","entity_id":"light.room","state":"input_boolean.house",
        "attribute":"color","for":1}"#;
    assert_eq!(
        check(Schema::Condition, source),
        Err(ConfigError::Invalid(vec![Issue {
            path: vec![],
            message: "Cannot use 'for' with an attribute".into(),
            code: None,
        }]))
    );
}

fn assert_projection_unsupported(source: &str) {
    assert_eq!(
        check(Schema::Condition, source),
        Err(ConfigError::Unsupported {
            path: vec![PathPart::Key("for".into())],
            feature: "state duration projection".into(),
        }),
        "{source}"
    );
}

#[test]
fn valid_timed_literal_state_still_requires_duration_projection() {
    assert_projection_unsupported(
        r#"{"condition":"state","entity_id":"light.room","state":"on","for":1}"#,
    );
}

#[test]
fn dotted_literals_and_malformed_helper_names_are_not_state_references() {
    assert_projection_unsupported(
        r#"{"condition":"state","entity_id":"light.room",
            "state":["sensor.threshold","input_boolean.house__guest"],"for":"00:00:01"}"#,
    );
}

#[test]
fn an_untimed_state_reference_remains_a_checked_draft() {
    let source = r#"{"condition":"state","entity_id":"light.room","state":"input_boolean.house"}"#;
    assert_eq!(
        check(Schema::Condition, source),
        Ok(json!({
            "value": {"condition":"state","entity_id":["light.room"],
                "state":"input_boolean.house","match":"all"},
            "templates": [],
        }))
    );
}
