use ha_automation::condition::config::{normalize, ConfigError, Issue, PathPart, Schema};
use ha_core::draft_input::DraftInput;

#[test]
fn an_invalid_loop_target_reports_the_original_condition_template_field() {
    let input = DraftInput::from_json(
        r#"{"condition":"template","value_template":"{% for a, in items %}{{ a }}{% endfor %}"}"#,
    )
    .unwrap();
    let error = normalize(Schema::Condition, &input).expect_err("invalid loop target was checked");
    assert_eq!(
        error,
        ConfigError::Invalid(vec![Issue {
            path: vec![PathPart::Key("value_template".into())],
            message: "invalid template (TemplateSyntaxError: expected token 'in', got 'items')"
                .into(),
            code: None,
        }])
    );
}

#[test]
fn a_missing_loop_target_reports_the_original_condition_template_field() {
    let input = DraftInput::from_json(
        r#"{"condition":"template","value_template":"{% for in items %}x{% endfor %}"}"#,
    )
    .unwrap();
    let error = normalize(Schema::Condition, &input).expect_err("missing loop target was checked");
    assert_eq!(
        error,
        ConfigError::Invalid(vec![Issue {
            path: vec![PathPart::Key("value_template".into())],
            message: "invalid template (TemplateSyntaxError: expected token 'in', got 'items')"
                .into(),
            code: None,
        }])
    );
}
