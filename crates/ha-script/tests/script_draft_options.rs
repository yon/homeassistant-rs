use ha_automation::condition::config::ConfigError;
use ha_script::action::config::{normalize_script, NormalizedScript};
use serde_json::{json, Value};

// Start at the raw input boundary so the same fixtures can exercise either key order.
fn draft(source: &str) -> Result<NormalizedScript, ConfigError> {
    normalize_script(&ha_core::draft_input::DraftInput::from_json(source).unwrap())
}

fn assert_issues(source: &str, expected: &Value) {
    let error = draft(source).expect_err("expected invalid script draft");
    let ConfigError::Invalid(issues) = error else {
        panic!("expected script diagnostics for {source}, got {error:?}");
    };
    assert_eq!(&json!(issues), expected, "{source}");
}

fn assert_partial_service_issues(source: &str, field: &str, expected: &Value) {
    let (issues, unsupported) = match draft(source) {
        Err(ConfigError::PartialInvalid {
            issues,
            unsupported,
        }) => (issues, Some(unsupported)),
        Err(ConfigError::Invalid(issues)) => (issues, None),
        result => panic!("expected known diagnostics for {source}, got {result:?}"),
    };
    assert_eq!(&json!(issues), expected, "{source}");
    let unsupported = unsupported.expect("known diagnostics must carry the incomplete status");
    assert_eq!(json!(unsupported.path), json!([0, field]), "{source}");
    assert_eq!(
        unsupported.feature, "templated script service names",
        "{source}"
    );
}

fn issue(field: &str, code: Option<&str>, message: &str) -> Value {
    json!({"path":[0, field], "code":code, "message":message})
}

fn extra(field: &str) -> Value {
    issue(field, Some("extra_keys_not_allowed"), "not a valid option")
}

#[test]
fn a_deferred_service_name_cannot_hide_an_extra_key() {
    let expected = json!([extra("random_option")]);
    assert_issues(
        r#"[{"service":"light.turn_on","random_option":1}]"#,
        &expected,
    );
    assert_partial_service_issues(
        r#"[{"service":"{{ x }}","random_option":1}]"#,
        "service",
        &expected,
    );
    assert_partial_service_issues(
        r#"[{"service_template":"{{ x }}","random_option":1}]"#,
        "service_template",
        &expected,
    );
}

#[test]
fn a_clean_deferred_service_is_still_outside_the_checked_script_draft() {
    let error = draft(r#"[{"action":"{{ x }}"}]"#).expect_err("service draft is outside scope");
    assert!(
        matches!(&error, ConfigError::Unsupported { path, .. } if json!(path) == json!([0,"action"])),
        "{error:?}"
    );
}

#[test]
fn invalid_action_name_and_extra_key_follow_source_order() {
    let name = issue(
        "action",
        None,
        "Service False does not match format <domain>.<name>",
    );
    let unknown = extra("random_option");
    assert_issues(
        r#"[{"action":false,"random_option":1}]"#,
        &json!([name, unknown]),
    );
    assert_issues(
        r#"[{"random_option":1,"action":false}]"#,
        &json!([unknown, name]),
    );
}

#[test]
fn invalid_legacy_service_is_reported_as_the_appended_action_key() {
    assert_issues(
        r#"[{"service":false,"random_option":1}]"#,
        &json!([
            extra("random_option"),
            issue(
                "action",
                None,
                "Service False does not match format <domain>.<name>"
            ),
        ]),
    );
}

#[test]
fn invalid_service_template_name_is_checked_even_when_it_has_no_template_syntax() {
    assert_issues(
        r#"[{"service_template":"unqualified","random_option":1}]"#,
        &json!([
            issue(
                "service_template",
                None,
                "Service unqualified does not match format <domain>.<name>"
            ),
            extra("random_option"),
        ]),
    );
}

#[test]
fn malformed_dynamic_service_name_uses_the_service_alternative_diagnostic() {
    assert_issues(
        r#"[{"action":"{{ x + }}","random_option":1}]"#,
        &json!([
            issue(
                "action",
                None,
                "Service {{ x + }} does not match format <domain>.<name>"
            ),
            extra("random_option"),
        ]),
    );
}

#[test]
fn service_rename_conflict_precedes_schema_validation() {
    assert_issues(
        r#"[{"service":"light.turn_on","action":"light.turn_off","random_option":1}]"#,
        &json!([{
            "path":[0],"code":null,
            "message":"Cannot specify both 'service' and 'action'. Please use 'action' only."
        }]),
    );
}

#[test]
fn exclusive_service_names_keep_independent_errors_before_the_group_error() {
    assert_partial_service_issues(
        r#"[{"service":"light.turn_on","service_template":"{{ x }}","random_option":1}]"#,
        "service_template",
        &json!([
            extra("random_option"),
            issue(
                "service name",
                Some("exclusive"),
                "two or more values in the same group of exclusion 'service name'"
            ),
        ]),
    );
}

#[test]
fn invalid_if_alias_is_reported_before_missing_then() {
    assert_issues(
        r#"[{"alias":null,"if":{"condition":"state","entity_id":"light.a","state":"on"}}]"#,
        &json!([
            issue("alias", None, "string value is None"),
            issue("then", Some("required"), "required key not provided"),
        ]),
    );
}

#[test]
fn invalid_if_alias_stays_invalid_with_a_valid_then() {
    assert_issues(
        r#"[{"alias":null,"if":{"condition":"state","entity_id":"light.a","state":"on"},"then":[]}]"#,
        &json!([issue("alias", None, "string value is None")]),
    );
}

#[test]
fn if_base_option_and_extra_errors_follow_both_source_orders() {
    let alias = issue("alias", None, "string value is None");
    let unknown = extra("random_option");
    let note = extra("note");
    let continue_on_error = issue("continue_on_error", None, "invalid boolean value nope");
    let then = issue("then", Some("required"), "required key not provided");
    assert_issues(
        r#"[{"alias":null,"if":{"condition":"state","entity_id":"light.a","state":"on"},"random_option":1,"enabled":"nope","note":{},"continue_on_error":"nope"}]"#,
        &json!([alias, unknown, note, continue_on_error, then]),
    );
    assert_issues(
        r#"[{"continue_on_error":"nope","note":{},"enabled":"nope","random_option":1,"if":{"condition":"state","entity_id":"light.a","state":"on"},"alias":null}]"#,
        &json!([continue_on_error, note, unknown, alias, then]),
    );
}

#[test]
fn service_base_errors_are_independent_of_the_name_and_extra_key() {
    assert_issues(
        r#"[{"action":false,"alias":null,"enabled":"nope","random_option":1}]"#,
        &json!([
            issue(
                "action",
                None,
                "Service False does not match format <domain>.<name>"
            ),
            issue("alias", None, "string value is None"),
            extra("random_option"),
        ]),
    );
}

#[test]
fn if_preserves_valid_base_options_and_the_source_field_order() {
    let source = r#"[{"else":[],"enabled":"off","alias":12,"if":{"condition":"state","entity_id":"light.a","state":"on"},"note":"front end","continue_on_error":"yes","then":[]}]"#;
    let report = serde_json::to_string(&draft(source).expect("valid if options")).unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&report).unwrap(),
        json!({"value":[{
            "else":[],"enabled":false,"alias":"12",
            "if":[{"condition":"state","entity_id":["light.a"],"state":"on","match":"all"}],
            "continue_on_error":true,"then":[],
        }], "templates":[]})
    );
    let positions = [
        "else",
        "enabled",
        "alias",
        "if",
        "continue_on_error",
        "then",
    ]
    .map(|key| report.find(&format!("\"{key}\":")).unwrap());
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "{report}"
    );
}

#[test]
fn if_reports_the_enabled_template_alongside_branch_templates_in_source_order() {
    let source = r#"[{"then":{"condition":"template","value_template":"{{ branch }}"},"enabled":"{{ gate }}","if":{"condition":"template","value_template":"{{ header }}"},"alias":"skip render","else":{"condition":"template","value_template":"{{ other }}"}}]"#;
    let report = draft(source).expect("valid if and deferred templates");
    assert_eq!(
        json!(report),
        json!({"value":[{
            "then":[{"condition":"template","value_template":"{{ branch }}"}],
            "enabled":"{{ gate }}",
            "if":[{"condition":"template","value_template":"{{ header }}"}],
            "alias":"skip render",
            "else":[{"condition":"template","value_template":"{{ other }}"}],
        }],"templates":[
            {"path":[0,"then",0,"value_template"],"source":"{{ branch }}"},
            {"path":[0,"enabled"],"source":"{{ gate }}"},
            {"path":[0,"if",0,"value_template"],"source":"{{ header }}"},
            {"path":[0,"else",0,"value_template"],"source":"{{ other }}"},
        ]})
    );
}

#[test]
fn script_action_suggests_alias_but_not_the_removed_note_field() {
    assert_issues(
        r#"[{"if":[],"then":[],"note":"front end","nott":"typo","aliass":"typo"}]"#,
        &json!([
            extra("nott"),
            issue(
                "aliass",
                Some("extra_keys_not_allowed"),
                "not a valid option, did you mean 'alias'?",
            ),
        ]),
    );
}

#[test]
fn script_if_enabled_keeps_the_compiler_error_at_its_field() {
    assert_issues(
        r#"[{"if":{"condition":"state","entity_id":"light.a","state":"on"},
             "then":[],"enabled":"{{ check(flag=1, flag=2) }}"}]"#,
        &json!([issue(
            "enabled",
            None,
            "invalid template (SyntaxError: keyword argument repeated: flag)"
        )]),
    );
}

#[test]
fn dynamic_service_names_cannot_replace_compiler_errors_with_a_format_error() {
    let fields = ["action", "service_template"];
    let actual = fields.map(|field| {
        let input = json!([{(field): "{{ check(flag=1, flag=2) }}"}]);
        match draft(&input.to_string()) {
            Err(ConfigError::Invalid(issues)) => Ok(json!(issues)),
            result => Err(format!(
                "expected a compiler diagnostic for {field}: {result:?}"
            )),
        }
    });
    assert_eq!(
        actual,
        fields.map(|field| Ok(json!([issue(
            field,
            None,
            "invalid template (SyntaxError: keyword argument repeated: flag)"
        )])))
    );
}

#[test]
fn a_legacy_service_compiler_diagnostic_uses_the_field_as_written() {
    assert_issues(
        r#"[{"service":"{{ check(flag=1, flag=2) }}"}]"#,
        &json!([issue(
            "service",
            None,
            "invalid template (SyntaxError: keyword argument repeated: flag)"
        )]),
    );
}

#[test]
fn recoverable_legacy_service_syntax_keeps_the_renamed_format_diagnostic() {
    assert_issues(
        r#"[{"service":"{{ bad + }}"}]"#,
        &json!([issue(
            "action",
            None,
            "Service {{ bad + }} does not match format <domain>.<name>"
        )]),
    );
}
