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

fn condition_issues(schema: Schema, value: &Value) -> Vec<Issue> {
    match condition(schema, value) {
        Err(ConfigError::Invalid(issues)) => issues,
        result => panic!("expected diagnostics for {value}, got {result:?}"),
    }
}

#[test]
fn a_compiler_error_cannot_make_a_condition_action_opaque() {
    let input = json!({"condition":"{{ check(flag=1, flag=2) }}", "note":"okay"});
    assert_eq!(
        condition_issues(Schema::ConditionAction, &input),
        vec![Issue {
            path: vec![PathPart::Key("condition".into())],
            message: "invalid template (SyntaxError: keyword argument repeated: flag)".into(),
            code: None,
        }]
    );
}

#[test]
fn a_failed_action_schema_cannot_discard_a_compiler_error() {
    // The ordinary extra key alone permits the base condition alternative.
    // Put it first so a compiler error cannot be lost behind that rejection.
    let input =
        DraftInput::from_json(r#"{"extra":0,"condition":"{{ check(flag=1, flag=2) }}"}"#).unwrap();
    let result = normalize(Schema::ConditionAction, &input);
    let Err(ConfigError::Invalid(issues)) = result else {
        panic!("expected a compiler diagnostic, got {result:?}");
    };
    assert!(
        issues.contains(&Issue {
            path: vec![PathPart::Key("condition".into())],
            message: "invalid template (SyntaxError: keyword argument repeated: flag)".into(),
            code: None,
        }),
        "{issues:?}"
    );
}

#[test]
fn a_bare_condition_list_item_keeps_the_compiler_diagnostic() {
    let input = json!([
        {"condition":"state", "entity_id":"light.a", "state":"on"},
        r#"{{ "\x61" == "a" and probe(limit=1, limit=2) }}"#,
    ]);
    assert_eq!(
        condition_issues(Schema::Conditions, &input),
        vec![Issue {
            path: vec![PathPart::Index(1)],
            message: "invalid template (SyntaxError: keyword argument repeated: limit)".into(),
            code: None,
        }]
    );
}

#[test]
fn a_recoverable_selector_can_stay_opaque_and_a_folded_call_is_still_a_template() {
    for opaque in [
        json!({"condition":"{{ bad + }}", "note":"okay"}),
        json!({"extra":0, "condition":"{{ 1 }}"}),
    ] {
        let draft = condition(Schema::ConditionAction, &opaque).unwrap();
        assert_eq!(json!(draft), json!({"value":opaque, "templates":[]}));
    }

    let source = r#"{{ "\x61" == "a" or probe(limit=1, limit=2) }}"#;
    let draft = condition(Schema::ConditionAction, &json!({"condition":source})).unwrap();
    assert_eq!(
        json!(draft),
        json!({
            "value":{"condition":"template", "value_template":source},
            "templates":[{"path":["value_template"], "source":source}],
        })
    );
}
