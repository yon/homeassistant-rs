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
    assert_script_diagnostic(input, path, INVALID_CALL);
}

fn assert_script_diagnostic(input: &str, path: &Value, message: &str) {
    let error = script(input).expect_err("expected a diagnostic in the script draft");
    let ConfigError::Invalid(issues) = error else {
        panic!("expected script diagnostics for {input}, got {error:?}");
    };
    assert_eq!(
        json!(issues),
        json!([{"path": path, "message": message, "code": null}])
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

#[test]
fn nested_string_escape_and_compiler_errors_keep_the_template_field_path() {
    let cases = [
        (
            r"{{ false and ('ok' '\U00110000') }}",
            "invalid template (TemplateSyntaxError: illegal Unicode character)",
        ),
        (
            r#"{{ ("\U00000061" == "a") and f(x=1,x=2) }}"#,
            "invalid template (SyntaxError: keyword argument repeated: x)",
        ),
    ];
    let issues = cases.map(|(source, _)| match script(&nested_script(source)) {
        Err(ConfigError::Invalid(issues)) => Ok(json!(issues)),
        other => Err(format!("expected a template diagnostic, got {other:?}")),
    });
    assert_eq!(
        issues,
        cases.map(|(_, message)| Ok(json!([{
            "path": [0, "else", 0, "if", 0, "value_template"],
            "message": message,
            "code": null,
        }]))),
    );
}

#[test]
fn a_nested_folded_string_comparison_preserves_the_original_template_source() {
    let source = r#"{{ ("\U00000061" == "a") or f(x=1,x=2) }}"#;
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

#[test]
fn a_nested_unverified_string_value_is_unsupported_at_its_own_field() {
    let input = nested_script(r"{{ ('\ud83d\ude00' == '😀') or f(x=1,x=2) }}");
    let error = script(&input).expect_err("unverified template must not certify the script");
    let ConfigError::Unsupported { path, feature } = error else {
        panic!("expected unsupported template at its source field, got {error:?}");
    };
    assert_eq!(
        json!(path),
        json!([0, "else", 0, "if", 0, "value_template"])
    );
    assert!(!feature.is_empty());
}

#[test]
fn a_compiler_error_in_an_if_branch_points_to_the_original_condition_selector() {
    let input = r#"[{"if":{"condition":"state","entity_id":"light.a","state":"on"},
                     "then":[{"condition":"state","entity_id":"light.a","state":"on"},
                             {"condition":"{{ \"\\x61\" == \"a\" and probe(limit=1, limit=2) }}"}]}]"#;
    assert_script_diagnostic(
        input,
        &json!([0, "then", 1, "condition"]),
        "invalid template (SyntaxError: keyword argument repeated: limit)",
    );
}

#[test]
fn an_unverified_condition_selector_does_not_disappear_behind_a_script_error() {
    let input = r#"[{"if":{"condition":"state","entity_id":"light.a","state":"on"},
                     "then":[{"condition":"{% include source %}"}],"alias":null}]"#;
    let error = script(input).unwrap_err();
    let ConfigError::PartialInvalid {
        issues,
        unsupported,
    } = error
    else {
        panic!("expected the alias error and an incomplete validation, got {error:?}");
    };
    assert_eq!(
        json!(issues),
        json!([{"path":[0,"alias"], "code":null, "message":"string value is None"}])
    );
    assert_eq!(json!(unsupported.path), json!([0, "then", 0, "condition"]));
    assert!(!unsupported.feature.is_empty());
}
