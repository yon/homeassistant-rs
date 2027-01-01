use ha_automation::condition::config::{normalize, ConfigError, Schema};
use ha_core::draft_input::DraftInput;
use serde_json::{json, Value};

fn condition(raw: &str) -> Result<Value, ConfigError> {
    normalize(Schema::Condition, &DraftInput::from_json(raw).unwrap()).map(|draft| json!(draft))
}

fn diagnostic(raw: &str) -> Value {
    let ConfigError::Invalid(issues) = condition(raw).unwrap_err() else {
        panic!("expected an invalid condition: {raw}");
    };
    json!(issues)
}

#[test]
fn condition_enabled_trims_only_outer_stock_whitespace() {
    let source = "{{ 3 }}\u{1e}{{ 4 }}";
    let input = json!({"condition":"and", "conditions":[],
        "enabled":format!("\u{1c}\u{1d}{source}\u{1e}\u{1f}")});
    assert_eq!(
        condition(&input.to_string()).unwrap(),
        json!({"value":{"condition":"and", "conditions":[], "enabled":source},
            "templates":[{"path":["enabled"], "source":source}]}),
    );
}

#[test]
fn malformed_condition_enabled_reports_the_trimmed_boolean_failure() {
    let input = r#"{"condition":"and","conditions":[],"enabled":"\u001c{{ Foo + }}\u001f"}"#;
    assert_eq!(
        diagnostic(input),
        json!([{"path":["enabled"], "code":null, "message":"invalid boolean value {{ foo + }}"}]),
    );
}

#[test]
fn explicit_value_template_trims_like_stock_but_never_coerces_boolean_text() {
    let input = r#"{"condition":"template","value_template":"\u001cYeS\u001f"}"#;
    assert_eq!(
        condition(input).unwrap(),
        json!({"value":{"condition":"template", "value_template":"YeS"},
            "templates":[{"path":["value_template"], "source":"YeS"}]}),
    );
}

#[test]
fn invalid_explicit_value_template_keeps_the_template_error() {
    let input = r#"{"condition":"template","value_template":"\u001c{{ Foo + }}\u001f"}"#;
    assert_eq!(
        diagnostic(input),
        json!([{"path":["value_template"], "code":null,
            "message":"invalid template (TemplateSyntaxError: unexpected 'end of print statement')"}]),
    );
}

#[test]
fn condition_alias_preserves_strings_and_uses_stock_scalar_spelling() {
    for (raw, alias) in [
        (r#""\u001c 1E-7 \u001f""#, "\u{1c} 1E-7 \u{1f}"),
        ("true", "True"),
        ("9007199254740993", "9007199254740993"),
        ("-0.0", "-0.0"),
        ("0.0001", "0.0001"),
        ("1e15", "1000000000000000.0"),
        ("1e-7", "1e-07"),
        ("1e-5", "1e-05"),
        ("1e16", "1e+16"),
    ] {
        let input = format!(r#"{{"condition":"and","conditions":[],"alias":{raw}}}"#);
        assert_eq!(
            condition(&input).unwrap(),
            json!({"value":{"condition":"and", "conditions":[], "alias":alias}, "templates":[]}),
            "alias {raw}",
        );
    }
}

#[test]
fn numeric_value_template_uses_stock_text_in_both_value_and_source() {
    let input = r#"{"condition":"template","value_template":1e-7}"#;
    assert_eq!(
        condition(input).unwrap(),
        json!({"value":{"condition":"template", "value_template":"1e-07"},
            "templates":[{"path":["value_template"], "source":"1e-07"}]}),
    );
}
