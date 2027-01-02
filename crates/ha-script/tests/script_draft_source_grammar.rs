use ha_automation::condition::config::{ConfigError, Issue, PathPart};
use ha_core::draft_input::DraftInput;
use ha_script::action::config::normalize_script;
use serde_json::{json, Value};

fn branch(source: &str) -> Value {
    json!([{
        "if": [{"condition": "state", "entity_id": ["light.room"], "state": ["on"], "match": "all"}],
        "then": [{"condition": "template", "value_template": source}],
    }])
}

#[test]
fn an_invalid_test_chain_reports_its_template_field_in_the_then_branch() {
    let draft = branch("{{ value is defined is defined }}");
    let input = DraftInput::from_json(&draft.to_string()).unwrap();
    let error = normalize_script(&input).expect_err("invalid nested template was checked");
    assert_eq!(
        error,
        ConfigError::Invalid(vec![Issue {
            path: vec![
                PathPart::Index(0),
                PathPart::Key("then".into()),
                PathPart::Index(0),
                PathPart::Key("value_template".into()),
            ],
            message:
                "invalid template (TemplateSyntaxError: You cannot chain multiple tests with is)"
                    .into(),
            code: None,
        }])
    );
}

#[test]
fn a_valid_grouped_test_keeps_its_source_and_path_in_the_then_branch() {
    let source = "{{ (value is defined) is defined }}";
    let draft = branch(source);
    let input = DraftInput::from_json(&draft.to_string()).unwrap();
    let checked = normalize_script(&input).unwrap();
    assert_eq!(
        json!(checked),
        json!({
            "value": draft,
            "templates": [{"path": [0, "then", 0, "value_template"], "source": source}],
        })
    );
}

#[test]
fn a_missing_loop_target_reports_the_original_nested_template_field() {
    let draft = branch("{% for in items %}x{% endfor %}");
    let input = DraftInput::from_json(&draft.to_string()).unwrap();
    let error = normalize_script(&input).expect_err("nested loop without a target was checked");
    assert_eq!(
        error,
        ConfigError::Invalid(vec![Issue {
            path: vec![
                PathPart::Index(0),
                PathPart::Key("then".into()),
                PathPart::Index(0),
                PathPart::Key("value_template".into()),
            ],
            message: "invalid template (TemplateSyntaxError: expected token 'in', got 'items')"
                .into(),
            code: None,
        }])
    );
}

#[test]
fn a_missing_capture_target_reports_the_original_nested_template_field() {
    let draft = json!([{
        "if": {"condition": "state", "entity_id": "light.room", "state": "on"},
        "then": [
            {"condition": "template", "value_template": "true"},
            {"condition": "template", "value_template": "{% set %}body{% endset %}"},
        ],
    }]);
    let input = DraftInput::from_json(&draft.to_string()).unwrap();
    let error = normalize_script(&input).expect_err("nested capture without a target was checked");
    assert_eq!(
        error,
        ConfigError::Invalid(vec![Issue {
            path: vec![
                PathPart::Index(0),
                PathPart::Key("then".into()),
                PathPart::Index(1),
                PathPart::Key("value_template".into()),
            ],
            message:
                "invalid template (TemplateSyntaxError: Expected an expression, got 'end of statement block')"
                    .into(),
            code: None,
        }])
    );
}
