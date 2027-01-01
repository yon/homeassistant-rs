use ha_automation::condition::config::{
    normalize, ConfigError, Issue, Normalized, PathPart, Schema,
};
use ha_core::draft_input::DraftInput;
use serde_json::{json, Value};

const INVALID_SOURCE: &str = "{{ f(*xs, *ys) }}";
const INVALID_CALL: &str =
    "invalid template (TemplateSyntaxError: invalid syntax for function call expression)";

fn condition(schema: Schema, value: &Value) -> Result<Normalized, ConfigError> {
    normalize(schema, &DraftInput::from_json(&value.to_string()).unwrap())
}

#[test]
fn explicit_template_condition_reports_invalid_call_at_its_field() {
    let input = json!({"condition": "template", "value_template": INVALID_SOURCE});
    assert_eq!(
        condition(Schema::Condition, &input).map(|draft| json!(draft)),
        Err(ConfigError::Invalid(vec![Issue {
            path: vec![PathPart::Key("value_template".into())],
            message: INVALID_CALL.into(),
            code: None,
        }]))
    );
}

#[test]
fn invalid_bare_template_condition_uses_the_dictionary_diagnostic() {
    assert_eq!(
        condition(Schema::Condition, &json!(INVALID_SOURCE)).map(|draft| json!(draft)),
        Err(ConfigError::Invalid(vec![Issue {
            path: vec![],
            message: "Expected a dictionary".into(),
            code: None,
        }]))
    );
}

#[test]
fn invalid_template_in_condition_action_selector_stays_opaque() {
    let input = json!({"condition": INVALID_SOURCE});
    let draft = condition(Schema::ConditionAction, &input).unwrap();
    assert_eq!(json!(draft), json!({"value": input, "templates": []}));
}

#[test]
fn valid_template_in_condition_action_selector_keeps_its_template_marker() {
    let source = "{{ f(*xs) }}";
    let draft = condition(Schema::ConditionAction, &json!({"condition": source})).unwrap();
    assert_eq!(
        json!(draft),
        json!({
            "value": {"condition": "template", "value_template": source},
            "templates": [{"path": ["value_template"], "source": source}],
        })
    );
}
