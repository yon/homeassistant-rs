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

#[test]
fn condition_enabled_list_escapes_nonprintable_unicode() {
    let input = r#"{"condition":"and","conditions":[],"enabled":["\u0085"]}"#;
    assert_eq!(
        diagnostic(input),
        json!([{"path":["enabled"], "code":null, "message":r"invalid boolean value ['\x85']"}]),
    );
}

#[test]
fn condition_enabled_mapping_escapes_nonprintable_keys_and_values() {
    let input = r#"{"condition":"and","conditions":[],"enabled":{"\u00a0":"\u2028"}}"#;
    assert_eq!(
        diagnostic(input),
        json!([{"path":["enabled"], "code":null,
            "message":r"invalid boolean value {'\xa0': '\u2028'}"}]),
    );
}

#[test]
fn condition_suggests_alias_but_not_the_removed_note_field() {
    let input =
        r#"{"condition":"and","conditions":[],"note":"front end","nott":"typo","aliass":"typo"}"#;
    assert_eq!(
        diagnostic(input),
        json!([
            {"path":["nott"], "code":"extra_keys_not_allowed", "message":"not a valid option"},
            {"path":["aliass"], "code":"extra_keys_not_allowed",
                "message":"not a valid option, did you mean 'alias'?"},
        ]),
    );
}

#[test]
fn condition_removes_text_notes_but_rejects_other_note_values() {
    let valid = r#"{"condition":"and","conditions":[],"note":"front end"}"#;
    assert_eq!(
        condition(valid).unwrap(),
        json!({"value":{"condition":"and", "conditions":[]}, "templates":[]}),
    );
    let invalid = r#"{"condition":"and","conditions":[],"note":{}}"#;
    assert_eq!(
        diagnostic(invalid),
        json!([{"path":["note"], "code":"extra_keys_not_allowed", "message":"not a valid option"}]),
    );
}

#[test]
fn condition_enabled_reports_the_compiler_error_instead_of_the_boolean_error() {
    let input = r#"{"condition":"state","entity_id":"light.a","state":"on",
                   "enabled":"{{ check(flag=1, flag=2) }}"}"#;
    assert_eq!(
        diagnostic(input),
        json!([{"path":["enabled"], "code":null,
            "message":"invalid template (SyntaxError: keyword argument repeated: flag)"}]),
    );
}

#[test]
fn custom_condition_options_cannot_replace_a_compiler_error_with_an_unknown_condition() {
    let input = r#"{"condition":"demo.check","enabled":"{{ check(flag=1, flag=2) }}"}"#;
    assert_eq!(
        diagnostic(input),
        json!([{"path":["enabled"], "code":null,
            "message":"invalid template (SyntaxError: keyword argument repeated: flag)"}]),
    );
}
