use super::*;
use serde_json::json;

// For fixtures whose assertions do not depend on object key order.
fn draft(input: &Value) -> DraftInput {
    DraftInput::from_json(&input.to_string()).unwrap()
}

// Reduced from the pinned test_condition_shorthand groups.
fn state() -> Value {
    json!({"condition":"state","entity_id":"light.a","state":"on"})
}
fn checked_state() -> Value {
    json!({"condition":"state","entity_id":["light.a"],"state":"on","match":"all"})
}
fn missing_state() -> Value {
    json!({"condition":"state","entity_id":"light.a"})
}
fn report(schema: Schema, input: Value) -> Value {
    json!(normalize(schema, &draft(&input)).unwrap())
}
fn errors(schema: Schema, input: Value) -> Vec<Value> {
    let Err(ConfigError::Invalid(issues)) = normalize(schema, &draft(&input)) else {
        panic!("expected validation errors for {input}");
    };
    issues.into_iter().map(|issue| json!(issue)).collect()
}
fn required(path: Value) -> Value {
    json!({"path":path,"message":"required key not provided","code":"required"})
}

#[test]
fn single_state_gets_entity_list_and_stock_match_default() {
    assert_eq!(
        report(Schema::Conditions, state()),
        json!({"value":[checked_state()],"templates":[]})
    );
}

#[test]
fn nested_groups_keep_operator_child_order_and_options() {
    let input =
        json!([{"or":[state(),{"and":[{"not":state()}],"note":"ui","enabled":false}],"alias":"x"}]);
    let expected = json!([{"condition":"or","conditions":[checked_state(),{
        "condition":"and","conditions":[{"condition":"not","conditions":[checked_state()]}],"enabled":false
    }],"alias":"x"}]);
    assert_eq!(report(Schema::Conditions, input)["value"], expected);
}

#[test]
fn custom_or_option_is_data_in_both_single_item_schemas() {
    let input = json!({"condition":"light.is_on","or":[state()]});
    for schema in [Schema::Condition, Schema::ConditionAction] {
        assert_eq!(
            report(schema, input.clone()),
            json!({"value":input,"templates":[]})
        );
    }
}

#[test]
fn all_empty_short_forms_match_their_explicit_operator() {
    for schema in [Schema::Condition, Schema::ConditionAction] {
        for (key, kind) in [
            ("and", "and"),
            ("or", "or"),
            ("not", "not"),
            ("condition", "and"),
        ] {
            let children = if key == "condition" {
                json!([])
            } else {
                Value::Null
            };
            let expected = json!({"value":{"condition":kind,"conditions":[]},"templates":[]});
            assert_eq!(
                report(schema, json!({key:children})),
                expected,
                "{key} in {schema:?}"
            );
            assert_eq!(
                report(schema, json!({"condition":kind,"conditions":children})),
                expected
            );
        }
    }
}

#[test]
fn template_values_are_marked_by_canonical_path() {
    let child = json!({"condition":"template","value_template":"{{ 1 }}"});
    let short = json!({"condition":[child],"enabled":"{{ 1 }}"});
    let long = json!({"condition":"and","conditions":[child],"enabled":"{{ 1 }}"});
    let expected = [
        json!({"path":["conditions",0,"value_template"],"source":"{{ 1 }}"}),
        json!({"path":["enabled"],"source":"{{ 1 }}"}),
    ];
    for schema in [Schema::Condition, Schema::ConditionAction] {
        let actual = report(schema, short.clone());
        assert_eq!(actual, report(schema, long.clone()));
        assert_eq!(actual["value"], long);
        let paths = actual["templates"].as_array().unwrap();
        assert_eq!(paths.len(), expected.len());
        assert!(expected.iter().all(|path| paths.contains(path)));
    }
}

#[test]
fn invalid_singleton_uses_source_keys_without_an_invented_index() {
    let input = json!([{"or":[{"not":missing_state()}]}]);
    assert_eq!(
        errors(Schema::Conditions, input),
        vec![required(json!([0, "or", 0, "not", "state"]))]
    );
}

#[test]
fn competing_shorthand_key_and_child_error_follow_source_order() {
    // The pinned invalid_and_with_or case, plus its opposite key order.
    let child = required(json!([0, "and", 0, "state"]));
    let extra =
        json!({"path":[0,"or"],"message":"not a valid option","code":"extra_keys_not_allowed"});
    assert_ordered_source_issues(
        Schema::Conditions,
        r#"[{"or":[{"condition":"state","entity_id":"light.a","state":"on"}],"and":[{"condition":"state","entity_id":"light.a"}]}]"#,
        vec![extra.clone(), child.clone()],
    );
    assert_ordered_source_issues(
        Schema::Conditions,
        r#"[{"and":[{"condition":"state","entity_id":"light.a"}],"or":[{"condition":"state","entity_id":"light.a","state":"on"}]}]"#,
        vec![child, extra],
    );
}

#[test]
fn shorthand_and_explicit_collect_both_template_and_missing_state_errors() {
    let children = json!([{"condition":"template","value_template":"{{ bad"},missing_state()]);
    for schema in [Schema::Condition, Schema::ConditionAction] {
        for (key, kind) in [
            ("and", "and"),
            ("or", "or"),
            ("not", "not"),
            ("condition", "and"),
        ] {
            for (input, key) in [
                (json!({key:children}), key),
                (
                    json!({"condition":kind,"conditions":children}),
                    "conditions",
                ),
            ] {
                let errors = errors(schema, input);
                assert_eq!(errors.len(), 2, "{key} in {schema:?}");
                assert!(errors.contains(&json!({
                    "path":[key,0,"value_template"],
                    "message":"invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)","code":null
                })));
                assert!(errors.contains(&required(json!([key, 1, "state"]))));
            }
        }
    }
}

#[test]
fn list_as_child_is_not_flattened() {
    let input = json!([{"or":[[state()]]}]);
    assert_eq!(
        errors(Schema::Conditions, input),
        vec![json!({"path":[0,"or",0],"message":"Expected a dictionary","code":null})]
    );
}

#[test]
fn long_form_state_keeps_stock_required_keys_and_for_hint() {
    let input = json!([{"condition":"state","or":[state()]}]);
    let errors = errors(Schema::Conditions, input);
    assert_eq!(errors.len(), 3);
    assert!(errors.contains(&required(json!([0, "entity_id"]))));
    assert!(errors.contains(&required(json!([0, "state"]))));
    assert!(errors.contains(&json!({"path":[0,"or"],"message":"not a valid option, did you mean 'for'?","code":"extra_keys_not_allowed"})));
}

#[test]
fn explicit_child_key_disables_shorthand_selection() {
    let input = json!([{"or":[state()],"conditions":[state()]}]);
    assert_eq!(
        errors(Schema::Conditions, input),
        vec![json!({
            "path":[0],"message":"Unexpected value for condition: 'None'. Expected a condition, a list of conditions or a valid template","code":null
        })]
    );
}

#[test]
fn invalid_options_stay_on_the_option_in_both_forms() {
    for schema in [Schema::Condition, Schema::ConditionAction] {
        for (key, message) in [
            ("alias", "value should be a string"),
            ("enabled", "invalid boolean value {}"),
        ] {
            let short = errors(schema, json!({"or":[state()],key:{}}));
            let long = errors(
                schema,
                json!({"condition":"or","conditions":[state()],key:{}}),
            );
            assert_eq!(short, long);
            assert_eq!(
                short,
                vec![json!({"path":[key],"message":message,"code":null})]
            );
        }
    }
}

#[test]
fn condition_list_owns_the_form_and_reports_competing_or_at_the_source_path() {
    // Add a competing `or` to the pinned list shorthand.
    let input = json!([{"or":[],"condition":[state()]}]);
    let prefix = [PathPart::Key("if".into()), PathPart::Index(2)];
    let Err(ConfigError::Invalid(issues)) =
        normalize_at(Schema::Conditions, &draft(&input), &prefix)
    else {
        panic!("expected a diagnostic for the competing shorthand key");
    };
    assert_eq!(
        json!(issues),
        json!([{"path":["if",2,0,"or"],"message":"not a valid option","code":"extra_keys_not_allowed"}])
    );
}

#[test]
fn excluded_builtin_conditions_are_not_accepted_as_custom_children() {
    // Substitute stock-accepted leaves for the state in the pinned singleton form.
    for leaf in [
        json!({"condition":"numeric_state","entity_id":"sensor.room","above":20}),
        json!({"condition":"device","device_id":"fixture_device","domain":"light","entity_id":"light.a","type":"is_on"}),
        json!({"condition":"time","after":"06:00:00"}),
        json!({"condition":"sun","before":"sunset"}),
        json!({"condition":"trigger","id":"fixture_trigger"}),
    ] {
        let input = json!({"or":leaf});
        let result = normalize(Schema::Conditions, &draft(&input));
        assert!(
            matches!(&result, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!(["or"])),
            "{input}: {result:?}"
        );
    }
}

#[test]
fn timed_state_reports_unsupported_at_its_for_field() {
    // Add a valid duration to the pinned singleton state form.
    let mut timed = state();
    timed["for"] = json!("00:00:01");
    let input = json!({"not":timed});
    let result = normalize(Schema::Conditions, &draft(&input));
    assert!(
        matches!(&result, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!(["not","for"])),
        "{result:?}"
    );
}

// Supplemental stock probes compare complete diagnostic arrays in emitted order.
fn assert_source_issues(schema: Schema, input: Value, expected: Vec<Value>) {
    assert_ordered_source_issues(schema, &input.to_string(), expected);
}

fn assert_ordered_source_issues(schema: Schema, input: &str, expected: Vec<Value>) {
    let result = normalize(schema, &DraftInput::from_json(input).unwrap());
    let Err(ConfigError::Invalid(issues)) = result else {
        panic!("expected source diagnostics for {input}, got {result:?}");
    };
    let actual: Vec<_> = issues.into_iter().map(|issue| json!(issue)).collect();
    assert_eq!(actual, expected, "{input}");
}

fn invalid_entity_reference(display: &str) -> Value {
    json!({
        "path":["entity_id"], "code":null,
        "message":format!("Entity {display} is neither a valid entity ID nor a valid UUID")
    })
}

#[test]
fn state_keeps_ordered_entity_and_lowercase_registry_references() {
    let registry = "a0".repeat(16);
    let input = json!({"condition":"state","entity_id":format!("Light.Room_A, {registry}"),
        "state":"on","match":"ANY"});
    assert_eq!(
        report(Schema::Condition, input),
        json!({"value":{"condition":"state","entity_id":["light.room_a",registry],
            "state":"on","match":"any"},"templates":[]})
    );
}

#[test]
fn state_draft_keeps_unicode_decimal_digits_without_widening_runtime_ids() {
    // Stock allows Unicode decimal digits in both parts of a draft reference.
    let input = json!({"condition":"state",
        "entity_id":["Light.Hall_1","Light.Room١","sensor٢.kitchen२"], "state":"on"});
    for id in ["light.room١", "sensor٢.kitchen२"] {
        assert!(id.parse::<ha_core::EntityId>().is_err(), "{id}");
    }
    let expected = json!({"value":{"condition":"state",
        "entity_id":["light.hall_1","light.room١","sensor٢.kitchen२"],
        "state":"on","match":"all"},"templates":[]});
    assert_eq!(
        normalize(Schema::Condition, &draft(&input)).map(|checked| json!(checked)),
        Ok(expected)
    );
}

#[test]
fn state_draft_rejects_numeric_characters_that_are_not_decimal_digits() {
    let input = json!({"condition":"state","entity_id":["light.room²"],"state":"on"});
    assert_eq!(
        errors(Schema::Condition, input),
        vec![invalid_entity_reference("light.room²")]
    );
}

#[test]
fn state_registry_list_member_keeps_one_terminal_newline() {
    let registry = format!("{}\n", "a0".repeat(16));
    let input = json!({"condition":"state","entity_id":["Light.Hall_1",registry],"state":"on"});
    let expected = json!({"value":{"condition":"state","entity_id":["light.hall_1",registry],
        "state":"on","match":"all"},"templates":[]});
    assert_eq!(
        normalize(Schema::Condition, &draft(&input)).map(|checked| json!(checked)),
        Ok(expected)
    );
}

#[test]
fn state_entity_list_does_not_trim_member_line_endings() {
    let registry = "a0".repeat(16);
    for id in [
        format!("{registry}\n\n"),
        format!("{registry}\r\n"),
        format!("{}\n", registry.to_uppercase()),
        "light.room_1\n".into(),
    ] {
        let input = json!({"condition":"state","entity_id":[id],"state":"on"});
        assert_eq!(
            errors(Schema::Condition, input),
            vec![invalid_entity_reference(&id)]
        );
    }
}

#[test]
fn state_rejects_uppercase_registry_reference_without_lowercasing_it() {
    let registry = "A0".repeat(16);
    let input = json!({"condition":"state","entity_id":registry,"state":"on"});
    assert_source_issues(
        Schema::Condition,
        input,
        vec![invalid_entity_reference(&registry)],
    );
}

#[test]
fn state_rejects_invalid_entity_id_syntax() {
    for id in [
        "not-an-entity",
        "light._room",
        "light.room_",
        "light.é",
        "light.room__a",
    ] {
        let input = json!({"condition":"state","entity_id":id,"state":"on"});
        assert_source_issues(Schema::Condition, input, vec![invalid_entity_reference(id)]);
    }
}

#[test]
fn state_entity_list_reports_only_first_invalid_string_at_the_field() {
    let input = json!({"condition":"state","entity_id":["light.a","not-an-entity","also-invalid"],
        "state":"on"});
    assert_source_issues(
        Schema::Condition,
        input,
        vec![invalid_entity_reference("not-an-entity")],
    );
}

#[test]
fn state_entity_list_reports_nonstring_member_with_stock_display_at_the_field() {
    let input = json!({"condition":"state","entity_id":["light.a",false,"light.room__a"],
        "state":"on"});
    assert_source_issues(
        Schema::Condition,
        input,
        vec![invalid_entity_reference("False")],
    );
}

#[test]
fn nested_state_entity_list_displays_first_invalid_object_at_the_field() {
    let input = json!([{"not":{"condition":"state",
        "entity_id":["light.hall_1",{"a":[true,null],"z":false},"also-invalid"],"state":"on"}}]);
    assert_eq!(
        errors(Schema::Conditions, input),
        vec![json!({
            "path":[0,"not","entity_id"],"code":null,
            "message":"Entity {'a': [True, None], 'z': False} is neither a valid entity ID nor a valid UUID"
        })]
    );
}

#[test]
fn nested_state_list_member_keeps_index_and_type_diagnostic() {
    let input = json!([{"not":{"condition":"state","entity_id":"light.a","state":["on",3]}}]);
    assert_source_issues(
        Schema::Conditions,
        input,
        vec![json!({"path":[0,"not","state",1],"code":"type","message":"expected str"})],
    );
}

fn invalid_state_fields() -> Vec<Value> {
    vec![
        invalid_entity_reference("light.room__a"),
        json!({"path":["match"],"code":"no_match","message":"expected 'all' or 'any'"}),
        json!({"path":["attribute"],"code":"type","message":"expected str"}),
    ]
}

#[test]
fn state_reports_entity_match_and_attribute_errors_at_their_own_fields() {
    let input = r#"{"condition":"state","entity_id":"light.room__a","state":"on",
        "match":"either","attribute":9}"#;
    assert_ordered_source_issues(Schema::Condition, input, invalid_state_fields());
}

#[test]
fn invalid_attribute_does_not_mask_field_errors_with_unsupported_state() {
    let input = r#"{"condition":"state","entity_id":"light.room__a","state":["on",3],
        "match":"either","attribute":9}"#;
    assert_ordered_source_issues(Schema::Condition, input, invalid_state_fields());
}

fn numeric_child() -> Value {
    json!({"condition":"numeric_state","entity_id":"sensor.x","above":3})
}

fn assert_partial_numeric_issues(
    schema: Schema,
    input: Value,
    unsupported_path: Value,
    expected: Vec<Value>,
) {
    let (issues, unsupported) = match normalize(schema, &draft(&input)) {
        Err(ConfigError::PartialInvalid {
            issues,
            unsupported,
        }) => (issues, Some(unsupported)),
        Err(ConfigError::Invalid(issues)) => (issues, None),
        result => panic!("expected known diagnostics for {input}, got {result:?}"),
    };
    let actual: Vec<_> = issues.into_iter().map(|issue| json!(issue)).collect();
    assert_eq!(actual, expected, "{input}");
    let unsupported = unsupported.expect("known diagnostics must carry the incomplete status");
    assert_eq!(json!(unsupported.path), unsupported_path, "{input}");
    assert_eq!(
        unsupported.feature, "numeric_state condition outside draft validation",
        "{input}"
    );
}

#[test]
fn unchecked_numeric_child_with_a_missing_field_is_not_fully_diagnosed() {
    // Stock finds a missing entity ID inside the selected `and` before the extra `or`.
    assert_partial_numeric_issues(
        Schema::Condition,
        json!({"and":[{"condition":"numeric_state"}],"or":[]}),
        json!(["and", 0]),
        vec![json!({"path":["or"],"code":"extra_keys_not_allowed","message":"not a valid option"})],
    );
}

#[test]
fn unsupported_numeric_child_does_not_hide_competing_parent_key() {
    let input = json!([{"and":[numeric_child()],"or":[]}]);
    assert_partial_numeric_issues(
        Schema::Conditions,
        input,
        json!([0, "and", 0]),
        vec![
            json!({"path":[0,"or"],"code":"extra_keys_not_allowed","message":"not a valid option"}),
        ],
    );
}

#[test]
fn unsupported_numeric_child_does_not_hide_invalid_state_sibling() {
    let input = json!([{"and":[numeric_child(),{"condition":"state"}]}]);
    assert_partial_numeric_issues(
        Schema::Conditions,
        input,
        json!([0, "and", 0]),
        vec![
            required(json!([0, "and", 1, "entity_id"])),
            required(json!([0, "and", 1, "state"])),
        ],
    );
}

#[test]
fn clean_parent_still_reports_unsupported_numeric_child_at_its_source() {
    let input = json!([{"and":[numeric_child()]}]);
    let actual = normalize(Schema::Conditions, &draft(&input));
    assert!(
        matches!(&actual, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!([0,"and",0])),
        "{actual:?}"
    );
}

#[test]
fn reordered_state_fields_reorder_the_complete_diagnostic_array() {
    // Exercise both key orders on the same invalid fields.
    let entity = invalid_entity_reference("bogus");
    let mode = json!({"path":["match"],"code":"no_match","message":"expected 'all' or 'any'"});
    let attribute = json!({"path":["attribute"],"code":"type","message":"expected str"});
    assert_ordered_source_issues(
        Schema::Condition,
        r#"{"condition":"state","entity_id":"bogus","match":"either","attribute":9,"state":"on"}"#,
        vec![entity.clone(), mode.clone(), attribute.clone()],
    );
    assert_ordered_source_issues(
        Schema::Condition,
        r#"{"condition":"state","attribute":9,"match":"either","entity_id":"bogus","state":"on"}"#,
        vec![attribute, mode, entity],
    );
}

#[test]
fn state_member_error_keeps_its_index_and_precedes_later_fields() {
    assert_ordered_source_issues(
        Schema::Condition,
        r#"{"condition":"state","state":["on",3],"match":"either","entity_id":"bogus"}"#,
        vec![
            json!({"path":["state",1],"code":"type","message":"expected str"}),
            json!({"path":["match"],"code":"no_match","message":"expected 'all' or 'any'"}),
            invalid_entity_reference("bogus"),
        ],
    );
}

#[test]
fn state_reports_invalid_and_missing_fields_before_the_attribute_duration_rule() {
    assert_ordered_source_issues(
        Schema::Condition,
        r#"{"condition":"state","attribute":9,"for":1,"match":"either"}"#,
        vec![
            json!({"path":["attribute"],"code":"type","message":"expected str"}),
            json!({"path":["match"],"code":"no_match","message":"expected 'all' or 'any'"}),
            required(json!(["entity_id"])),
            required(json!(["state"])),
        ],
    );
}

#[test]
fn malformed_state_duration_is_reported_at_for_before_the_attribute_rule() {
    let input = json!({"condition":"state","entity_id":"light.a","state":"on",
        "attribute":"color","for":"nonsense"});
    assert_source_issues(
        Schema::Condition,
        input,
        vec![json!({"path":["for"],"code":null,
            "message":"offset nonsense should be format 'HH:MM', 'HH:MM:SS' or 'HH:MM:SS.F'"})],
    );
}

#[test]
fn valid_state_fields_reach_the_attribute_duration_rule() {
    let input = json!({"condition":"state","entity_id":"light.a","state":"on",
        "attribute":"color","for":1});
    assert_source_issues(
        Schema::Condition,
        input,
        vec![json!({"path":[],"code":null,"message":"Cannot use 'for' with an attribute"})],
    );
}

fn expected_dictionary(path: Value) -> Value {
    json!({"path":path,"code":null,"message":"Expected a dictionary"})
}

#[test]
fn malformed_template_shorthand_does_not_inherit_unsupported_sibling_state() {
    let malformed = json!("{{ bad");
    assert_source_issues(
        Schema::Condition,
        malformed.clone(),
        vec![expected_dictionary(json!([]))],
    );
    assert_partial_numeric_issues(
        Schema::Conditions,
        json!([malformed, numeric_child()]),
        json!([1]),
        vec![expected_dictionary(json!([0]))],
    );
    assert_partial_numeric_issues(
        Schema::Conditions,
        json!([numeric_child(), malformed]),
        json!([0]),
        vec![expected_dictionary(json!([1]))],
    );
}

#[test]
fn template_shorthand_with_unknown_filter_keeps_its_nested_dictionary_error() {
    assert_partial_numeric_issues(
        Schema::Condition,
        json!({"and":[numeric_child(),"{{ 1 | arch_review_missing }}"]}),
        json!(["and", 0]),
        vec![expected_dictionary(json!(["and", 1]))],
    );
}

#[test]
fn condition_action_tries_valid_template_shorthand_before_the_custom_alternative() {
    let source = "{{ value }}";
    assert_eq!(
        report(Schema::ConditionAction, json!({"condition":source})),
        json!({"value":{"condition":"template","value_template":source},
            "templates":[{"path":["value_template"],"source":source}]})
    );
}

#[test]
fn condition_action_falls_back_to_opaque_custom_data_when_shorthand_has_an_extra_key() {
    let input = json!({"condition":"{{ value }}","other":1});
    assert_eq!(
        report(Schema::ConditionAction, input.clone()),
        json!({"value":input,"templates":[]})
    );
}

#[test]
fn condition_action_falls_back_without_marking_rejected_shorthand_as_a_template() {
    let input = json!({"condition":"{{ 1 | arch_review_missing }}"});
    assert_eq!(
        report(Schema::ConditionAction, input.clone()),
        json!({"value":input,"templates":[]})
    );
}

#[test]
fn explicit_template_condition_action_keeps_its_own_template_error() {
    assert_source_issues(
        Schema::ConditionAction,
        json!({"condition":"template","value_template":"{{ 1 | arch_review_missing }}"}),
        vec![json!({"path":["value_template"],"code":null,
            "message":"invalid template (TemplateAssertionError: No filter named 'arch_review_missing'.)"})],
    );
}
