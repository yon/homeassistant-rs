use ha_automation::condition::config::ConfigError;
use ha_core::draft_input::DraftInput;
use ha_script::action::config::{normalize_script, NormalizedScript};
use serde_json::{json, Value};

const INVALID_CALL: &str =
    "invalid template (TemplateSyntaxError: invalid syntax for function call expression)";

fn script(input: &str) -> Result<NormalizedScript, ConfigError> {
    normalize_script(&DraftInput::from_json(input).unwrap())
}

fn assert_invalid_call(input: &str, path: &Value) {
    let error = script(input).expect_err("expected an invalid call in the script draft");
    let ConfigError::Invalid(issues) = error else {
        panic!("expected script diagnostics for {input}, got {error:?}");
    };
    assert_eq!(
        json!(issues),
        json!([{"path": path, "message": INVALID_CALL, "code": null}])
    );
}

fn nested_script(source: &str) -> String {
    // Preserve stock input order: the outer if template precedes the else template.
    format!(
        r#"[{{"if":[{{"condition":"template","value_template":"{{{{ gate }}}}"}}],"then":[],
             "else":[{{"if":[{{"condition":"template","value_template":{}}}],"then":[]}}]}}]"#,
        json!(source)
    )
}

#[test]
fn invalid_call_in_script_if_keeps_the_full_template_field_path() {
    let input =
        r#"[{"if":[{"condition":"template","value_template":"{{ f(*xs, *ys) }}"}],"then":[]}]"#;
    assert_invalid_call(input, &json!([0, "if", 0, "value_template"]));
}

#[test]
fn a_nested_script_branch_cannot_hide_unreachable_invalid_call_syntax() {
    let input = nested_script("{{ false and f(**keys, **other) }}");
    assert_invalid_call(&input, &json!([0, "else", 0, "if", 0, "value_template"]));
}

#[test]
fn valid_unresolved_call_in_nested_script_keeps_its_source_marker() {
    let source = "{{ f(**keys) }}";
    let input = nested_script(source);
    let value: Value = serde_json::from_str(&input).unwrap();
    assert_eq!(
        json!(script(&input).unwrap()),
        json!({
            "value": value,
            "templates": [
                {"path": [0, "if", 0, "value_template"], "source": "{{ gate }}"},
                {"path": [0, "else", 0, "if", 0, "value_template"], "source": source},
            ],
        })
    );
}
