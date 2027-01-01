use super::*;
use serde_json::{json, Value};

// For fixtures whose assertions do not depend on object key order.
fn draft(input: &Value) -> DraftInput {
    DraftInput::from_json(&input.to_string()).unwrap()
}

#[test]
fn condition_actions_are_normalized_without_reinterpreting_custom_options() {
    let state = json!({"condition":"state","entity_id":"light.a","state":"on"});
    let canonical = json!({"condition":"state","entity_id":["light.a"],"state":"on","match":"all"});
    let custom = json!({"condition":"light.is_on","or":[state]});
    let input = json!([{"condition":[state]},{"or":[state]},custom]);
    assert_eq!(
        json!(normalize_script(&draft(&input)).unwrap()),
        json!({
            "value":[{"condition":"and","conditions":[canonical]},{"condition":"or","conditions":[canonical]},custom],
            "templates":[]
        })
    );
}

#[test]
fn nested_if_uses_condition_schema_and_retains_script_path() {
    let input =
        json!([{"if":[{"or":[{"condition":"template","value_template":"{{ bad"}]}],"then":[]}]);
    let Err(ConfigError::Invalid(errors)) = normalize_script(&draft(&input)) else {
        panic!("expected structured invalid script");
    };
    assert_eq!(
        json!(errors),
        json!([{
            "path":[0,"if",0,"or",0,"value_template"],
            "message":"invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)","code":null
        }])
    );
}

#[test]
fn delay_owns_the_action_and_rejects_the_logical_key() {
    let input =
        json!([{"or":[{"condition":"state","entity_id":"light.a","state":"on"}],"delay":1}]);
    let Err(ConfigError::Invalid(errors)) = normalize_script(&draft(&input)) else {
        panic!("expected structured invalid script");
    };
    assert_eq!(
        json!(errors),
        json!([{"path":[0,"or"],"message":"not a valid option","code":"extra_keys_not_allowed"}])
    );
}

#[test]
fn delay_in_an_if_else_arm_is_not_a_checked_condition_action() {
    // Put a stock-accepted delay into the otherwise empty branch of a condition draft.
    let state = json!({"condition":"state","entity_id":"light.a","state":"on"});
    let input = json!([{"if":[state],"then":[],"else":[{"delay":1}]}]);
    let result = normalize_script(&draft(&input));
    assert!(
        matches!(&result, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!([0,"else",0])),
        "{result:?}"
    );
}

fn assert_script_diagnostics(input: DraftInput, expected: Value) {
    let error = normalize_script(&input).expect_err("expected invalid script draft");
    let ConfigError::Invalid(errors) = error else {
        panic!("expected structured script diagnostics, got {error:?}");
    };
    assert_eq!(json!(errors), expected);
}

fn assert_partial_script_diagnostics(
    input: DraftInput,
    path: Value,
    feature: &str,
    expected: Value,
) {
    let (issues, unsupported) = match normalize_script(&input) {
        Err(ConfigError::PartialInvalid {
            issues,
            unsupported,
        }) => (issues, Some(unsupported)),
        Err(ConfigError::Invalid(issues)) => (issues, None),
        result => panic!("expected known script diagnostics, got {result:?}"),
    };
    assert_eq!(json!(issues), expected);
    let unsupported = unsupported.expect("known diagnostics must carry the incomplete status");
    assert_eq!(json!(unsupported.path), path);
    assert_eq!(unsupported.feature, feature);
}

#[test]
fn if_reports_nested_missing_state_and_missing_then() {
    assert_script_diagnostics(
        draft(&json!([{"if":[{"or":[{"condition":"state","entity_id":"light.a"}]}]}])),
        json!([
            {"path":[0,"if",0,"or",0,"state"],"code":"required","message":"required key not provided"},
            {"path":[0,"then"],"code":"required","message":"required key not provided"}
        ]),
    );
}

#[test]
fn if_reports_errors_from_both_list_branches_in_order() {
    assert_script_diagnostics(
        DraftInput::from_json(
            r#"[{
            "if":{"condition":"state","entity_id":"light.a","state":"on"},
            "then":[{"condition":"template"}],
            "else":[{"not":false}]
        }]"#,
        )
        .unwrap(),
        json!([
            {"path":[0,"then",0,"value_template"],"code":"required","message":"required key not provided"},
            {"path":[0,"else",0,"not"],"code":null,"message":"Expected a dictionary"}
        ]),
    );
}

#[test]
fn if_reports_header_and_both_mapping_branch_errors_in_order() {
    assert_script_diagnostics(
        DraftInput::from_json(
            r#"[{
            "if":{"condition":"state"},
            "then":{"condition":"template"},
            "else":{"not":false}
        }]"#,
        )
        .unwrap(),
        json!([
            {"path":[0,"if","entity_id"],"code":"required","message":"required key not provided"},
            {"path":[0,"if","state"],"code":"required","message":"required key not provided"},
            {"path":[0,"then","value_template"],"code":"required","message":"required key not provided"},
            {"path":[0,"else","not"],"code":null,"message":"Expected a dictionary"}
        ]),
    );
}

#[test]
fn if_reports_header_errors_before_extra_key() {
    assert_script_diagnostics(
        DraftInput::from_json(r#"[{"if":{"condition":"state"},"then":[],"extra":0}]"#).unwrap(),
        json!([
            {"path":[0,"if","entity_id"],"code":"required","message":"required key not provided"},
            {"path":[0,"if","state"],"code":"required","message":"required key not provided"},
            {"path":[0,"extra"],"code":"extra_keys_not_allowed","message":"not a valid option"}
        ]),
    );
}

#[test]
fn script_reports_invalid_siblings_on_both_sides_of_valid_unsupported_step() {
    assert_partial_script_diagnostics(
        draft(&json!([{"not":false},{"delay":1},{"condition":"template"}])),
        json!([1]),
        "script action schema outside condition validation",
        json!([
            {"path":[0,"not"],"code":null,"message":"Expected a dictionary"},
            {"path":[2,"value_template"],"code":"required","message":"required key not provided"}
        ]),
    );
}

#[test]
fn unchecked_script_step_does_not_mask_sibling_if_errors_or_look_fully_validated() {
    // Stock also reports [0, "entity_id"], which the unchecked step does not validate.
    assert_partial_script_diagnostics(
        draft(&json!([
            {"condition":"numeric_state"},
            {"if":{"condition":"state","entity_id":"light.room","state":"on"},"else":1}
        ])),
        json!([0]),
        "numeric_state condition outside draft validation",
        json!([
            {"path":[1,"else"],"code":null,"message":"expected dictionary"},
            {"path":[1,"then"],"code":"required","message":"required key not provided"}
        ]),
    );
}

#[test]
fn if_merges_two_partial_branches_and_a_later_error_in_source_order() {
    let input = DraftInput::from_json(
        r#"[{"then":[{"delay":1},false],
             "if":[{"and":[{"condition":"numeric_state"}],"or":[]}],
             "else":{"condition":"template"}}]"#,
    )
    .unwrap();
    assert_partial_script_diagnostics(
        input,
        json!([0, "then", 0]),
        "script action schema outside condition validation",
        json!([
            {"path":[0,"then",1],"code":null,"message":"expected dictionary"},
            {"path":[0,"if",0,"or"],"code":"extra_keys_not_allowed","message":"not a valid option"},
            {"path":[0,"else","value_template"],"code":"required","message":"required key not provided"}
        ]),
    );
}

#[test]
fn service_and_service_template_report_the_named_exclusion_group() {
    assert_partial_script_diagnostics(
        draft(&json!([{"service":"light.turn_on","service_template":"{{ x }}"}])),
        json!([0, "service_template"]),
        "templated script service names",
        json!([{
            "path":[0,"service name"],"code":"exclusive",
            "message":"two or more values in the same group of exclusion 'service name'"
        }]),
    );
}

#[test]
fn service_and_action_keep_the_action_name_conflict_diagnostic() {
    assert_script_diagnostics(
        draft(&json!([{"service":"light.turn_on","action":"light.turn_off"}])),
        json!([{
            "path":[0],"code":null,
            "message":"Cannot specify both 'service' and 'action'. Please use 'action' only."
        }]),
    );
}

#[test]
fn state_condition_owns_an_action_with_a_service_key() {
    assert_script_diagnostics(
        draft(
            &json!([{"condition":"state","entity_id":"light.a","state":"on","action":"light.turn_on"}]),
        ),
        json!([{"path":[0,"action"],"code":"extra_keys_not_allowed","message":"not a valid option"}]),
    );
}

#[test]
fn valid_if_normalizes_its_header_and_both_branches() {
    let state = json!({"condition":"state","entity_id":"light.a","state":"on"});
    let canonical = json!({"condition":"state","entity_id":["light.a"],"state":"on","match":"all"});
    let input = json!([{"if":state,"then":{"or":state},"else":[{"not":state}]}]);
    assert_eq!(
        json!(normalize_script(&draft(&input)).unwrap()),
        json!({
            "value":[{
                "if":[canonical],
                "then":[{"condition":"or","conditions":[canonical]}],
                "else":[{"condition":"not","conditions":[canonical]}]
            }],
            "templates":[]
        })
    );
}

#[test]
fn if_reports_else_errors_first_when_else_is_the_first_source_key() {
    let input = DraftInput::from_json(
        r#"[{"else":{"not":false},"if":{"condition":"state"},"then":{"condition":"template"}}]"#,
    )
    .unwrap();
    assert_script_diagnostics(
        input,
        json!([
            {"path":[0,"else","not"],"code":null,"message":"Expected a dictionary"},
            {"path":[0,"if","entity_id"],"code":"required","message":"required key not provided"},
            {"path":[0,"if","state"],"code":"required","message":"required key not provided"},
            {"path":[0,"then","value_template"],"code":"required","message":"required key not provided"}
        ]),
    );
}

#[test]
fn if_reports_an_extra_key_first_when_it_is_the_first_source_key() {
    let input =
        DraftInput::from_json(r#"[{"extra":0,"if":{"condition":"state"},"then":[]}]"#).unwrap();
    assert_script_diagnostics(
        input,
        json!([
            {"path":[0,"extra"],"code":"extra_keys_not_allowed","message":"not a valid option"},
            {"path":[0,"if","entity_id"],"code":"required","message":"required key not provided"},
            {"path":[0,"if","state"],"code":"required","message":"required key not provided"}
        ]),
    );
}

#[test]
fn script_and_condition_drafts_share_the_same_config_error_type() {
    let result = normalize_script(&DraftInput::NULL);
    assert!(
        (&result as &dyn std::any::Any)
            .is::<Result<NormalizedScript, ha_automation::condition::config::ConfigError>>(),
        "normalize_script returned {} instead of a Result with the shared ConfigError",
        std::any::type_name_of_val(&result)
    );
}
