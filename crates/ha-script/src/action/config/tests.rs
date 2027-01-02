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

fn condition_draft_alternatives(action: &str) -> [(Value, Result<Value, ConfigError>, Value); 4] {
    let parse = |input: &str| DraftInput::from_json(input).unwrap();
    let script = |input: &str| normalize_script(&parse(input)).map(|checked| json!(checked));
    let value: Value = serde_json::from_str(action).unwrap();
    [
        (
            json!(["condition"]),
            config::normalize(Schema::ConditionAction, &parse(action))
                .map(|checked| json!(checked)),
            value.clone(),
        ),
        (
            json!([0, "condition"]),
            script(&format!("[{action}]")),
            json!([value]),
        ),
        (
            json!([0, "then", 0, "condition"]),
            script(&format!(r#"[{{"if":[],"then":[{action}]}}]"#)),
            json!([{"if":[],"then":[value]}]),
        ),
        (
            json!([0, "else", "condition"]),
            script(&format!(r#"[{{"if":[],"then":[],"else":{action}}}]"#)),
            json!([{"if":[],"then":[],"else":[value]}]),
        ),
    ]
}

// Reduced from the stock comparison: duplicate keywords after an include and inside a macro.
const UNCHECKED_SHORTHANDS: [&str; 2] = [
    "{% include source %}{{ f(x=1, x=2) }}",
    "{% macro m() %}{{ f(x=1, x=2) }}{% endmacro %}",
];

fn assert_template_is_not_checked(before: &str, after: &str) {
    let mut failures = Vec::new();
    for source in UNCHECKED_SHORTHANDS {
        let action = format!(r#"{{{before}"condition":{}{after}}}"#, json!(source));
        for (path, result, _) in condition_draft_alternatives(&action) {
            let has_template_issue = |issues: &[Issue]| {
                issues.iter().any(|issue| {
                    json!(issue.path) == path && issue.message.starts_with("invalid template (")
                })
            };
            let reports_template_problem = match &result {
                Err(ConfigError::Invalid(issues)) => has_template_issue(issues),
                Err(ConfigError::Unsupported { path: at, .. }) => json!(at) == path,
                Err(ConfigError::PartialInvalid {
                    issues,
                    unsupported,
                }) => json!(unsupported.path) == path || has_template_issue(issues),
                Ok(_) => false,
            };
            if !reports_template_problem {
                failures.push(format!("{action} at {path}: {result:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn unchecked_shorthand_without_extra_keys_keeps_its_source_path() {
    assert_template_is_not_checked("", "");
}

#[test]
fn extra_key_before_unchecked_shorthand_does_not_enable_custom_fallback() {
    assert_template_is_not_checked(r#""extra":0,"#, "");
}

#[test]
fn extra_key_after_unchecked_shorthand_does_not_enable_custom_fallback() {
    assert_template_is_not_checked("", r#","extra":0"#);
}

#[test]
fn known_recoverable_and_excluded_valid_shorthand_still_fall_back_to_opaque_data() {
    for action in [
        r#"{"condition":"{{ bad + }}"}"#,
        r#"{"extra":0,"condition":"{{ bad + }}"}"#,
        r#"{"condition":"{{ bad + }}","extra":0}"#,
        r#"{"extra":0,"condition":"{{ f(x=1) }}"}"#,
        r#"{"condition":"{{ f(x=1) }}","extra":0}"#,
    ] {
        for (path, result, value) in condition_draft_alternatives(action) {
            assert_eq!(
                result,
                Ok(json!({"value":value,"templates":[]})),
                "{action} at {path}"
            );
        }
    }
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

const UNCHECKED_SCRIPT_ACTION: &str = "script action schema outside condition validation";

fn ordered_draft(input: &str) -> DraftInput {
    DraftInput::from_json(input).unwrap()
}

macro_rules! unchecked_action_with_extra {
    ($test:ident, $field:literal, $value:literal) => {
        #[test]
        fn $test() {
            // Stock also diagnoses the action value. An extra key cannot stand for that check.
            let source = concat!("[{\"", $field, "\":", $value, ",\"unlisted_field\":0}]");
            assert_partial_script_diagnostics(
                ordered_draft(source),
                json!([0]),
                UNCHECKED_SCRIPT_ACTION,
                json!([
                    {"path":[0,"unlisted_field"],"code":"extra_keys_not_allowed","message":"not a valid option"}
                ]),
            );
        }
    };
}

unchecked_action_with_extra!(
    wait_template_body_is_unchecked,
    "wait_template",
    r#""{{ bad + }}""#
);
unchecked_action_with_extra!(event_body_is_unchecked, "event", "null");
unchecked_action_with_extra!(scene_body_is_unchecked, "scene", r#""light.a""#);
unchecked_action_with_extra!(repeat_body_is_unchecked, "repeat", "{}");
unchecked_action_with_extra!(choose_body_is_unchecked, "choose", "[{}]");
unchecked_action_with_extra!(
    wait_for_trigger_body_is_unchecked,
    "wait_for_trigger",
    "[{}]"
);
unchecked_action_with_extra!(variables_body_is_unchecked, "variables", "[]");
unchecked_action_with_extra!(stop_body_is_unchecked, "stop", "[]");
unchecked_action_with_extra!(parallel_body_is_unchecked, "parallel", "[false]");
unchecked_action_with_extra!(sequence_body_is_unchecked, "sequence", "[false]");
unchecked_action_with_extra!(
    conversation_response_body_is_unchecked,
    "set_conversation_response",
    "[]"
);

#[test]
fn device_checks_base_options_without_rejecting_integration_fields() {
    assert_partial_script_diagnostics(
        ordered_draft(r#"[{"device_id":"device","integration_option":true,"alias":null}]"#),
        json!([0]),
        UNCHECKED_SCRIPT_ACTION,
        json!([{"path":[0,"alias"],"code":null,"message":"string value is None"}]),
    );
}

#[test]
fn unchecked_delay_keeps_base_and_extra_diagnostics_in_input_order() {
    assert_partial_script_diagnostics(
        ordered_draft(
            r#"{"note":{},"delay":{"seconds":"not a number"},"delai":0,"enabled":[],"continue_on_error":"NOPE"}"#,
        ),
        json!([]),
        UNCHECKED_SCRIPT_ACTION,
        json!([
            {"path":["note"],"code":"extra_keys_not_allowed","message":"not a valid option"},
            {"path":["delai"],"code":"extra_keys_not_allowed","message":"not a valid option, did you mean 'delay'?"},
            {"path":["enabled"],"code":null,"message":"invalid boolean value []"},
            {"path":["continue_on_error"],"code":null,"message":"invalid boolean value nope"}
        ]),
    );
}

#[test]
fn unchecked_if_steps_keep_the_first_child_location_and_surrounding_errors() {
    assert_partial_script_diagnostics(
        ordered_draft(
            r#"[{"if":[{"condition":"state","entity_id":"light.a"}],
                 "then":[{"delay":{"seconds":"not a number"},"unexpected_field":true},
                         {"condition":"template"}],
                 "else":{"wait_template":"{{ bad + }}","alias":null}},{"not":false}]"#,
        ),
        json!([0, "then", 0]),
        UNCHECKED_SCRIPT_ACTION,
        json!([
            {"path":[0,"if",0,"state"],"code":"required","message":"required key not provided"},
            {"path":[0,"then",0,"unexpected_field"],"code":"extra_keys_not_allowed","message":"not a valid option"},
            {"path":[0,"then",1,"value_template"],"code":"required","message":"required key not provided"},
            {"path":[0,"else","alias"],"code":null,"message":"string value is None"},
            {"path":[1,"not"],"code":null,"message":"Expected a dictionary"}
        ]),
    );
}

#[test]
fn a_proven_numeric_delay_can_report_complete_base_and_extra_errors() {
    assert_script_diagnostics(
        ordered_draft(r#"{"delai":0,"delay":2.5,"alias":null}"#),
        json!([
            {"path":["delai"],"code":"extra_keys_not_allowed","message":"not a valid option, did you mean 'delay'?"},
            {"path":["alias"],"code":null,"message":"string value is None"}
        ]),
    );
}

#[test]
fn a_zero_delay_and_an_extra_key_are_fully_diagnosed() {
    assert_script_diagnostics(
        ordered_draft(r#"[{"delay":0,"extra":0}]"#),
        json!([{"path":[0,"extra"],"code":"extra_keys_not_allowed","message":"not a valid option"}]),
    );
}

#[test]
fn a_proven_numeric_delay_cannot_hide_a_base_error_without_any_extra_keys() {
    assert_script_diagnostics(
        ordered_draft(r#"[{"delay":1,"enabled":[]}]"#),
        json!([{"path":[0,"enabled"],"code":null,"message":"invalid boolean value []"}]),
    );
}

#[test]
fn an_unchecked_delay_is_incomplete_even_when_stock_finds_only_the_extra_key() {
    assert_partial_script_diagnostics(
        ordered_draft(r#"[{"delay":"{{ next_delay }}","or":[]}]"#),
        json!([0]),
        UNCHECKED_SCRIPT_ACTION,
        json!([{"path":[0,"or"],"code":"extra_keys_not_allowed","message":"not a valid option"}]),
    );
}

#[test]
fn a_negative_numeric_delay_cannot_be_assumed_valid() {
    let input = ordered_draft(r#"[{"delay":-2,"extra":0}]"#);
    let extra = json!({
        "path":[0,"extra"],"code":"extra_keys_not_allowed","message":"not a valid option"
    });
    match normalize_script(&input).unwrap_err() {
        ConfigError::Invalid(issues) => assert_eq!(
            json!(issues),
            json!([{"path":[0,"delay"],"code":null,"message":"Time period should be positive"}, extra])
        ),
        ConfigError::PartialInvalid {
            issues,
            unsupported,
        } => {
            assert_eq!(json!(issues), json!([extra]));
            assert_eq!(json!(unsupported.path), json!([0]));
            assert_eq!(unsupported.feature, UNCHECKED_SCRIPT_ACTION);
        }
        error => panic!("expected the known extra-key diagnostic, got {error:?}"),
    }
}

#[test]
fn a_numeric_delay_without_errors_still_cannot_make_a_checked_script_draft() {
    let error = normalize_script(&ordered_draft(r#"[{"delay":1}]"#)).unwrap_err();
    assert!(
        matches!(&error, ConfigError::Unsupported { path, feature }
            if json!(path) == json!([0]) && feature == UNCHECKED_SCRIPT_ACTION),
        "{error:?}"
    );
}

#[test]
fn unchecked_service_data_keeps_the_service_step_incomplete() {
    assert_partial_script_diagnostics(
        ordered_draft(r#"{"action":"light.turn_on","data":[],"unexpected_field":true}"#),
        json!([]),
        UNCHECKED_SCRIPT_ACTION,
        json!([
            {"path":["unexpected_field"],"code":"extra_keys_not_allowed","message":"not a valid option"}
        ]),
    );
}

#[test]
fn a_service_base_error_does_not_stop_stock_from_checking_data_templates() {
    assert_partial_script_diagnostics(
        ordered_draft(
            r#"[{"alias":null,"service":"light.turn_on","data_template":{"payload":"{{ bad + }}"}}]"#,
        ),
        json!([0]),
        UNCHECKED_SCRIPT_ACTION,
        json!([{"path":[0,"alias"],"code":null,"message":"string value is None"}]),
    );
}

#[test]
fn unchecked_service_target_also_keeps_the_service_step_incomplete() {
    assert_partial_script_diagnostics(
        ordered_draft(
            r#"[{"action":"light.turn_on","target":{"entity_id":"not_an_entity"},"unexpected_field":true}]"#,
        ),
        json!([0]),
        UNCHECKED_SCRIPT_ACTION,
        json!([
            {"path":[0,"unexpected_field"],"code":"extra_keys_not_allowed","message":"not a valid option"}
        ]),
    );
}

#[test]
fn service_name_conflict_preflight_stops_before_base_and_data_errors() {
    assert_script_diagnostics(
        ordered_draft(
            r#"[{"service":"light.turn_on","action":"light.turn_off","data":[],"alias":null,"unexpected_field":true}]"#,
        ),
        json!([{
            "path":[0],"code":null,
            "message":"Cannot specify both 'service' and 'action'. Please use 'action' only."
        }]),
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
