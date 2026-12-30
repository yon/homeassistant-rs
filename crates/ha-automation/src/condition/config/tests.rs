use super::*;
use serde_json::json;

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
    json!(normalize(schema, &input).unwrap())
}
fn errors(schema: Schema, input: Value) -> Vec<Value> {
    let Err(ConfigError::Invalid(issues)) = normalize(schema, &input) else {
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
fn ambiguous_keys_do_not_hide_child_errors() {
    let errors = errors(
        Schema::Conditions,
        json!([{"and":[missing_state()],"or":[state()]}]),
    );
    assert_eq!(errors.len(), 2);
    assert!(errors.contains(
        &json!({"path":[0,"or"],"message":"not a valid option","code":"extra_keys_not_allowed"})
    ));
    assert!(errors.contains(&required(json!([0, "and", 0, "state"]))));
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
    let Err(ConfigError::Invalid(issues)) = normalize_at(Schema::Conditions, &input, &prefix)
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
        let result = normalize(Schema::Conditions, &input);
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
    let result = normalize(Schema::Conditions, &input);
    assert!(
        matches!(&result, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!(["not","for"])),
        "{result:?}"
    );
}

// Supplemental probes against the stock condition schemas. Compare complete
// diagnostics by source owner, independent of traversal order.
fn assert_source_issues(schema: Schema, input: Value, mut expected: Vec<Value>) {
    let result = normalize(schema, &input);
    let Err(ConfigError::Invalid(issues)) = result else {
        panic!("expected source diagnostics for {input}, got {result:?}");
    };
    let mut actual: Vec<_> = issues.into_iter().map(|issue| json!(issue)).collect();
    actual.sort_by_cached_key(Value::to_string);
    expected.sort_by_cached_key(Value::to_string);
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
    let input = json!({"condition":"state","entity_id":"light.room__a","state":"on",
        "match":"either","attribute":9});
    assert_source_issues(Schema::Condition, input, invalid_state_fields());
}

#[test]
fn invalid_attribute_does_not_mask_field_errors_with_unsupported_state() {
    let input = json!({"condition":"state","entity_id":"light.room__a","state":["on",3],
        "match":"either","attribute":9});
    assert_source_issues(Schema::Condition, input, invalid_state_fields());
}

fn numeric_child() -> Value {
    json!({"condition":"numeric_state","entity_id":"sensor.x","above":3})
}

#[test]
fn unsupported_numeric_child_does_not_hide_competing_parent_key() {
    let input = json!([{"and":[numeric_child()],"or":[]}]);
    assert_source_issues(
        Schema::Conditions,
        input,
        vec![
            json!({"path":[0,"or"],"code":"extra_keys_not_allowed","message":"not a valid option"}),
        ],
    );
}

#[test]
fn unsupported_numeric_child_does_not_hide_invalid_state_sibling() {
    let input = json!([{"and":[numeric_child(),{"condition":"state"}]}]);
    assert_source_issues(
        Schema::Conditions,
        input,
        vec![
            required(json!([0, "and", 1, "entity_id"])),
            required(json!([0, "and", 1, "state"])),
        ],
    );
}

#[test]
fn clean_parent_still_reports_unsupported_numeric_child_at_its_source() {
    let input = json!([{"and":[numeric_child()]}]);
    let actual = normalize(Schema::Conditions, &input);
    assert!(
        matches!(&actual, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!([0,"and",0])),
        "{actual:?}"
    );
}
