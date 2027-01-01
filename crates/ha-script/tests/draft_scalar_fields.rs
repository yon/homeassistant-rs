use ha_automation::condition::config::ConfigError;
use ha_core::draft_input::DraftInput;
use ha_script::action::config::{normalize_script, NormalizedScript};
use serde_json::{json, Value};

fn script(raw: &str) -> Result<NormalizedScript, ConfigError> {
    normalize_script(&DraftInput::from_json(raw).unwrap())
}

fn diagnostics(raw: &str) -> Value {
    let ConfigError::Invalid(issues) = script(raw).unwrap_err() else {
        panic!("expected invalid script: {raw}");
    };
    json!(issues)
}

#[test]
fn action_and_condition_enabled_preserve_the_same_unrendered_template() {
    let source = "{{ NotRendered }}";
    let input = r#"[{"if":[],"then":[],"enabled":"\u001c{{ NotRendered }}\u001f"},
        {"condition":"and","conditions":[],"enabled":"\u001c{{ NotRendered }}\u001f"}]"#;
    assert_eq!(
        json!(script(input).unwrap()),
        json!({"value":[
            {"if":[], "then":[], "enabled":source},
            {"condition":"and", "conditions":[], "enabled":source}],
            "templates":[{"path":[0,"enabled"], "source":source},
                {"path":[1,"enabled"], "source":source}]}),
    );
}

#[test]
fn action_and_nested_condition_enabled_report_the_same_boolean_fallback() {
    let input = r#"[{"if":[],"then":[],"enabled":"\u001c{{ Foo + }}\u001f"},
        {"if":[{"condition":"and","conditions":[],"enabled":"\u001c{{ Foo + }}\u001f"}],"then":[]}]"#;
    let message = "invalid boolean value {{ foo + }}";
    assert_eq!(
        diagnostics(input),
        json!([{"path":[0,"enabled"], "code":null, "message":message},
            {"path":[1,"if",0,"enabled"], "code":null, "message":message}]),
    );
}

#[test]
fn explicit_script_condition_template_keeps_interior_whitespace() {
    let input = r#"[{"if":[{"condition":"template","value_template":"\u001c{{ 3 }}\u001e{{ 4 }}\u001f"}],"then":[]}]"#;
    let source = "{{ 3 }}\u{1e}{{ 4 }}";
    assert_eq!(
        json!(script(input).unwrap()),
        json!({"value":[{"if":[{"condition":"template", "value_template":source}], "then":[]}],
            "templates":[{"path":[0,"if",0,"value_template"], "source":source}]}),
    );
}

#[test]
fn a_script_action_alias_uses_stock_float_spelling_without_trimming_text_aliases() {
    let input = r#"[{"if":[],"then":[],"alias":"\u001c 1E-7 \u001f"},
        {"if":[],"then":[],"alias":1e-7}]"#;
    assert_eq!(
        json!(script(input).unwrap()),
        json!({"value":[{"if":[], "then":[], "alias":"\u{1c} 1E-7 \u{1f}"},
            {"if":[], "then":[], "alias":"1e-07"}], "templates":[]}),
    );
}

#[test]
fn numeric_template_in_a_script_condition_has_stock_scalar_source_at_its_path() {
    let input = r#"[{"condition":"template","value_template":1e-7}]"#;
    assert_eq!(
        json!(script(input).unwrap()),
        json!({"value":[{"condition":"template", "value_template":"1e-07"}],
            "templates":[{"path":[0,"value_template"], "source":"1e-07"}]}),
    );
}

#[test]
fn continue_on_error_is_boolean_only_and_belongs_to_the_script_action() {
    let literal = r#"[{"if":[],"then":[],"continue_on_error":"\u001cYeS\u001f"}]"#;
    assert_eq!(
        json!(script(literal).unwrap()),
        json!({"value":[{"if":[], "then":[], "continue_on_error":true}], "templates":[]}),
    );
    let invalid = r#"[{"if":[],"then":[],"continue_on_error":"\u001c{{ Foo }}\u001f"},
        {"condition":"and","conditions":[],"continue_on_error":true}]"#;
    assert_eq!(
        diagnostics(invalid),
        json!([{"path":[0,"continue_on_error"], "code":null,
            "message":"invalid boolean value {{ foo }}"},
            {"path":[1,"continue_on_error"], "code":"extra_keys_not_allowed",
                "message":"not a valid option"}]),
    );
}

#[test]
fn script_action_enabled_list_escapes_nonprintable_unicode() {
    let input = r#"[{"if":[],"then":[],"enabled":["\u0085"]}]"#;
    assert_eq!(
        diagnostics(input),
        json!([{"path":[0,"enabled"], "code":null, "message":r"invalid boolean value ['\x85']"}]),
    );
}

#[test]
fn script_action_enabled_mapping_escapes_nonprintable_keys_and_values() {
    let input = r#"[{"if":[],"then":[],"enabled":{"\u00a0":"\u2028"}}]"#;
    assert_eq!(
        diagnostics(input),
        json!([{"path":[0,"enabled"], "code":null,
            "message":r"invalid boolean value {'\xa0': '\u2028'}"}]),
    );
}

#[test]
fn diagnostic_strings_keep_printable_unicode_and_stock_escapes_in_scripts() {
    let readable = json!(["café 😺", "it's", "both'\"\\\t\n\r\u{7f}"]);
    let input = json!([
        {"if":[], "then":[], "enabled":readable},
        {"if":[{"condition":"and", "conditions":[], "enabled":readable}], "then":[]},
    ]);
    let message = r#"invalid boolean value ['café 😺', "it's", 'both\'"\\\t\n\r\x7f']"#;
    assert_eq!(
        diagnostics(&input.to_string()),
        json!([
            {"path":[0,"enabled"], "code":null, "message":message},
            {"path":[1,"if",0,"enabled"], "code":null, "message":message},
        ]),
    );
}
