use super::{execute, Outcome, Request, RequestError};
use serde_json::{json, Value};

fn input(kind: &str, value: Value, display: &str) -> Value {
    json!({"value":{"kind":kind,"value":value},"display":display})
}

fn text(value: &str) -> Value {
    input("string", json!(value), value)
}

fn preview() -> Value {
    json!({"kind":"preview","name":"Test","attribute":"state"})
}

fn validate(target: Value, validator: Value, input: Value) -> Value {
    json!({"op":"validate","target":target,"validator":validator,"input":input})
}

fn expect(request: Value, result: Value, diagnostic: Option<&str>) {
    let request: Request = serde_json::from_value(request).expect("test request matches wire");
    let outcome: Outcome = serde_json::from_value(json!({"result":result,"diagnostic":diagnostic}))
        .expect("test outcome matches wire");
    assert_eq!(execute(request), Ok(outcome));
}

fn expect_binding_rejection(request: Value) {
    if let Ok(request) = serde_json::from_value::<Request>(request) {
        let result = execute(request);
        assert!(
            matches!(result, Err(RequestError::Invalid(_))),
            "malformed wire input must be rejected before producing an outcome: {result:?}"
        );
    }
}

#[test]
fn direct_enum_members_take_precedence_over_boolean_fallback() {
    expect(
        validate(
            preview(),
            json!({"kind":"enum","members":["on","other"],"on":"other"}),
            text(" On "),
        ),
        json!({"kind":"enum_member","value":"on"}),
        None,
    );
}

#[test]
fn deprecated_enum_member_is_absent_from_the_ordered_diagnostic() {
    expect(
        validate(
            preview(),
            json!({"kind":"enum","members":["mmmm","beer","is","good"],"deprecated":["beer"],"off":"mmmm"}),
            text("BeeR"),
        ),
        json!({"kind":"null"}),
        Some(
            "Received invalid state: BeeR for entity Test, expected one of mmmm, is, good, 0, false, no, off, disable",
        ),
    );
}

#[test]
fn custom_true_token_overrides_a_canonical_false_token() {
    expect(
        validate(
            preview(),
            json!({"kind":"boolean","as_true":["off"]}),
            text(" OfF "),
        ),
        json!({"kind":"bool","value":true}),
        None,
    );
}

#[test]
fn opted_in_absence_does_not_diagnose_exact_case_folded_sentinels() {
    let mut request = validate(preview(), json!({"kind":"string"}), text("UnavailablE"));
    request["none_on_unknown_unavailable"] = json!(true);
    expect(request.clone(), json!({"kind":"null"}), None);
    request["input"] = text(" unavailable ");
    expect(
        request,
        json!({"kind":"string","value":" unavailable "}),
        None,
    );
}

#[test]
fn malformed_tagged_integer_is_a_binding_error() {
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"number","return_type":"int"}),
        input("int", json!("oops"), "oops"),
    ));
}

#[test]
fn malformed_tagged_float_is_a_binding_error() {
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"number","return_type":"float"}),
        input("float", json!("oops"), "oops"),
    ));
}

#[test]
fn invalid_numeric_text_is_a_template_result_instead_of_a_binding_error() {
    expect(
        validate(
            preview(),
            json!({"kind":"number","return_type":"int"}),
            text("oops"),
        ),
        json!({"kind":"null"}),
        Some("Received invalid state: oops for entity Test, expected a number"),
    );
}

#[test]
fn enum_mapping_must_be_declared_but_can_still_point_to_a_deprecated_member() {
    let mut validator =
        json!({"kind":"enum","members":["beer","good"],"deprecated":["beer"],"off":"undeclared"});
    expect_binding_rejection(validate(preview(), validator.clone(), text("off")));
    validator["off"] = json!("beer");
    expect(
        validate(preview(), validator, text("off")),
        json!({"kind":"enum_member","value":"beer"}),
        None,
    );
}

#[test]
fn python_integer_is_not_narrowed_or_rounded_by_the_wire() {
    let huge = format!("1{}", "0".repeat(400));
    expect(
        validate(
            preview(),
            json!({"kind":"number","return_type":"int"}),
            input("int", json!(huge), &huge),
        ),
        json!({"kind":"int","value":huge}),
        None,
    );
}

#[test]
fn finite_number_truncates_before_the_inclusive_bound_check() {
    expect(
        validate(
            preview(),
            json!({"kind":"number","return_type":"int","bounds":{"kind":"inclusive","min":{"float":"0.0"},"max":{"float":"0.0"}}}),
            text("-0.9"),
        ),
        json!({"kind":"int","value":"0"}),
        None,
    );
}

#[test]
fn inclusive_bounds_reject_a_finite_value_and_diagnose_the_original_input() {
    let validator = json!({"kind":"number","return_type":"float","bounds":{"kind":"inclusive","min":{"float":"0.0"},"max":{"float":"100.0"}}});
    expect(
        validate(preview(), validator, text("324.4564")),
        json!({"kind":"null"}),
        Some(
            "Received invalid state: 324.4564 for entity Test, expected a number between 0.0 and 100.0",
        ),
    );
}

#[test]
fn nonfinite_float_and_bool_log_the_original_value_for_assigned_entities() {
    for (value, shown) in [
        (input("float", json!("nan"), "nan"), "nan"),
        (input("bool", json!(true), "True"), "True"),
    ] {
        expect(
            validate(
                json!({"kind":"assigned","entity_id":"test.test","attribute":"state"}),
                json!({"kind":"number","return_type":"float"}),
                value,
            ),
            json!({"kind":"null"}),
            Some(&format!(
                "Received invalid test state: {shown} for entity test.test, expected a number"
            )),
        );
    }
}

#[test]
fn ordered_list_coercion_uses_python_display_only_for_a_list() {
    expect(
        validate(
            preview(),
            json!({"kind":"list_of_strings"}),
            input(
                "list",
                json!([
                    text("beer"),
                    json!({"value":{"kind":"null"},"display":"None"}),
                    input("bool", json!(true), "True")
                ]),
                "['beer', None, True]",
            ),
        ),
        json!({"kind":"strings","value":["beer","None","True"]}),
        None,
    );
    expect(
        validate(
            preview(),
            json!({"kind":"list_of_strings"}),
            input("set", json!([text("beer")]), "{'beer'}"),
        ),
        json!({"kind":"null"}),
        Some("Received invalid state: {'beer'} for entity Test, expected a list of strings"),
    );
}

#[test]
fn an_empty_list_returns_empty_strings_unless_none_on_empty_is_enabled() {
    let empty = input("list", json!([]), "[]");
    expect(
        validate(preview(), json!({"kind":"list_of_strings"}), empty.clone()),
        json!({"kind":"strings","value":[]}),
        None,
    );
    expect(
        validate(
            preview(),
            json!({"kind":"list_of_strings","none_on_empty":true}),
            empty,
        ),
        json!({"kind":"null"}),
        None,
    );
}

#[test]
fn membership_snapshot_is_required_but_can_be_explicitly_null() {
    let mut validator = json!({"kind":"item_in_list","items_attribute":"bar"});
    expect_binding_rejection(validate(preview(), validator.clone(), text("anything")));
    validator["items"] = Value::Null;
    expect(
        validate(preview(), validator, text("anything")),
        json!({"kind":"null"}),
        Some("Received invalid state: anything for entity Test, bar is empty"),
    );
}

#[test]
fn changing_ordered_membership_uses_the_latest_list_and_returns_the_input() {
    let item = input(
        "dict",
        json!([[text("junk"), text("stuff")]]),
        "{'junk': 'stuff'}",
    );
    let mut request = validate(
        preview(),
        json!({"kind":"item_in_list","items":[text("beer"),text("is"),text("GOOD")]}),
        item.clone(),
    );
    expect(
        request.clone(),
        json!({"kind":"null"}),
        Some(
            "Received invalid state: {'junk': 'stuff'} for entity Test, expected one of beer, is, GOOD",
        ),
    );
    request["validator"]["items"] = json!([text("beer"), text("is"), text("GOOD"), item]);
    expect(request, json!({"kind":"input"}), None);
}

#[test]
fn membership_checks_object_identity_before_nonreflexive_numeric_equality() {
    let mut same_nan = input("float", json!("nan"), "nan");
    same_nan["object_id"] = json!("same");
    let mut different_nan = same_nan.clone();
    different_nan["object_id"] = json!("different");
    let request = validate(
        preview(),
        json!({"kind":"item_in_list","items":[same_nan]}),
        different_nan,
    );
    expect(
        request.clone(),
        json!({"kind":"null"}),
        Some("Received invalid state: nan for entity Test, expected one of nan"),
    );
    let mut same = request;
    same["input"]["object_id"] = json!("same");
    expect(same, json!({"kind":"input"}), None);
}

#[test]
fn stringifying_membership_returns_new_text_and_empty_source_reports_its_attribute() {
    let mut request = validate(
        preview(),
        json!({"kind":"item_in_list","items":[text("1")],"items_attribute":"bar","stringify_result":true}),
        input("int", json!("1"), "1"),
    );
    expect(request.clone(), json!({"kind":"string","value":"1"}), None);
    request["validator"]["items"] = json!([]);
    expect(
        request,
        json!({"kind":"null"}),
        Some("Received invalid state: 1 for entity Test, bar is empty"),
    );
}

#[test]
fn urls_preserve_an_accepted_url_and_reject_relative_paths() {
    let validator = json!({"kind":"url"});
    expect(
        validate(preview(), validator.clone(), text("https://foo.bar")),
        json!({"kind":"string","value":"https://foo.bar"}),
        None,
    );
    expect(
        validate(preview(), validator, text("/local/thing")),
        json!({"kind":"null"}),
        Some("Received invalid state: /local/thing for entity Test, expected a url"),
    );
}

#[test]
fn string_accepts_a_set_display_but_rejects_a_similarly_rendered_dict() {
    expect(
        validate(
            preview(),
            json!({"kind":"string"}),
            input("set", json!([text("junk")]), "{'junk'}"),
        ),
        json!({"kind":"string","value":"{'junk'}"}),
        None,
    );
    expect(
        validate(
            preview(),
            json!({"kind":"string"}),
            input("dict", json!([]), "{}"),
        ),
        json!({"kind":"null"}),
        Some("Received invalid state: {} for entity Test, expected a string"),
    );
}

#[test]
fn display_and_repair_identifiers_use_distinct_priorities() {
    let mut request = json!({"op":"identifier","kind":"display","platform":"sensor","config":{"template_name":"Kitchen","default_entity_id":"sensor.kitchen","unique_id":"kitchen"}});
    expect(
        request.clone(),
        json!({"kind":"string","value":"name: Kitchen"}),
        None,
    );
    request["kind"] = json!("repair");
    request["section_unique_id"] = json!("first_floor");
    expect(
        request.clone(),
        json!({"kind":"string","value":"unique_id: first_floor-kitchen"}),
        None,
    );
    request["config"]["unique_id"] = Value::Null;
    expect(
        request,
        json!({"kind":"string","value":"default_entity_id: sensor.kitchen"}),
        None,
    );
}

#[test]
fn display_identifier_skips_the_platform_default_template_name() {
    expect(
        json!({"op":"identifier","kind":"display","platform":"sensor","config":{"template_name":"Template Sensor","unique_id":"kitchen"}}),
        json!({"kind":"string","value":"unique_id: kitchen"}),
        None,
    );
}

#[test]
fn url_accepts_only_the_typed_text_and_returns_that_url() {
    let validator = json!({"kind":"url"});
    let supplied_url = "https://other.example.com";
    expect(
        validate(
            preview(),
            validator,
            input("string", json!("https://example.com/path"), supplied_url),
        ),
        json!({"kind":"string","value":"https://example.com/path"}),
        None,
    );
}

#[test]
fn url_display_cannot_turn_an_invalid_typed_value_into_a_url() {
    let validator = json!({"kind":"url"});
    let supplied_url = "https://other.example.com";
    for value in [
        input("string", json!("/relative/path"), supplied_url),
        input("int", json!("42"), supplied_url),
    ] {
        expect(
            validate(preview(), validator.clone(), value),
            json!({"kind":"null"}),
            Some(
                "Received invalid state: https://other.example.com for entity Test, expected a url",
            ),
        );
    }
}

#[test]
fn stringify_uses_the_checked_primitive_values() {
    for (value, expected) in [
        (input("bool", json!(true), "False"), "True"),
        (input("int", json!("42"), "0"), "42"),
        (input("float", json!("1e-7"), "0.0"), "1e-07"),
        (input("float", json!("-0.0"), "0.0"), "-0.0"),
        (input("float", json!("nan"), "inf"), "nan"),
    ] {
        expect(
            validate(preview(), json!({"kind":"string"}), value),
            json!({"kind":"string","value":expected}),
            None,
        );
    }
}

#[test]
fn ordered_list_strings_are_derived_from_checked_elements_including_nested_values() {
    let members = json!([
        input("string", json!("actual"), "forged"),
        {"value":{"kind":"null"},"display":"not None"},
        input("float", json!("1.25"), "9.9"),
        input(
            "dict",
            json!([[text("key"), input("list", json!([text("can't"), text("line\nend")]), "wrong nested list")]]),
            "wrong mapping",
        ),
        input("set", json!([text("item")]), "wrong set"),
    ]);
    expect(
        validate(
            preview(),
            json!({"kind":"list_of_strings"}),
            input("list", members, "wrong outer list"),
        ),
        json!({"kind":"strings","value":["actual","None","1.25", "{'key': [\"can't\", 'line\\nend']}", "{'item'}"]}),
        None,
    );
}

#[test]
fn stringifying_membership_uses_typed_text_for_both_matching_and_output() {
    let validator = json!({"kind":"item_in_list","items":[text("42")],"stringify_result":true});
    expect(
        validate(preview(), validator.clone(), input("int", json!("42"), "0")),
        json!({"kind":"string","value":"42"}),
        None,
    );
}

#[test]
fn stringifying_membership_cannot_match_a_forged_display() {
    let validator = json!({"kind":"item_in_list","items":[text("42")],"stringify_result":true});
    expect(
        validate(preview(), validator, input("int", json!("0"), "42")),
        json!({"kind":"null"}),
        Some("Received invalid state: 42 for entity Test, expected one of 42"),
    );
}

fn identified(mut value: Value, token: &str) -> Value {
    value["object_id"] = json!(token);
    value
}

#[test]
fn contradictory_identity_cannot_make_unrelated_input_and_snapshot_values_equal() {
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"item_in_list","items":[identified(text("allowed"), "one")]}),
        identified(text("different"), "one"),
    ));
}

#[test]
fn identity_validation_visits_nested_nodes_before_the_absence_shortcut() {
    let items = json!([input(
        "dict",
        json!([[
            identified(text("key"), "one"),
            identified(input("int", json!("1"), "1"), "one")
        ]]),
        "{'key': 1}",
    )]);
    let mut request = validate(
        preview(),
        json!({"kind":"item_in_list","items":items}),
        text("unknown"),
    );
    request["none_on_unknown_unavailable"] = json!(true);
    expect_binding_rejection(request);
}

#[test]
fn equal_python_numbers_of_different_types_are_not_the_same_object() {
    let validator =
        json!({"kind":"item_in_list","items":[identified(input("int", json!("1"), "1"), "one")]});
    let boolean = input("bool", json!(true), "True");
    expect_binding_rejection(validate(
        preview(),
        validator.clone(),
        identified(boolean.clone(), "one"),
    ));
    expect(
        validate(preview(), validator, identified(boolean, "two")),
        json!({"kind":"input"}),
        None,
    );
}

#[test]
fn stringify_renders_a_set_from_its_checked_members() {
    expect(
        validate(
            preview(),
            json!({"kind":"string"}),
            input("set", json!([text("real")]), "{'forged'}"),
        ),
        json!({"kind":"string","value":"{'real'}"}),
        None,
    );
}

#[test]
fn stringify_uses_python_shortest_decimal_at_a_float_tie() {
    // Both adjacent decimal spellings round to the same float. Python chooses .2.
    let expected = "1419113683446041.2";
    expect(
        validate(
            preview(),
            json!({"kind":"string"}),
            input("float", json!(expected), "stale display"),
        ),
        json!({"kind":"string","value":expected}),
        None,
    );
}

#[test]
fn a_float_tie_uses_the_same_python_text_in_nested_list_output() {
    let expected = "-1419113683446041.2";
    let inner = input(
        "list",
        json!([input("float", json!(expected), "stale element")]),
        "stale list",
    );
    expect(
        validate(
            preview(),
            json!({"kind":"list_of_strings"}),
            input("list", json!([inner]), "stale outer list"),
        ),
        json!({"kind":"strings","value":["[-1419113683446041.2]"]}),
        None,
    );
}

#[test]
fn stringifying_membership_matches_the_python_float_tie_spelling() {
    let expected = "1419113683446041.2";
    expect(
        validate(
            preview(),
            json!({"kind":"item_in_list","items":[text(expected)],"stringify_result":true}),
            input("float", json!(expected), "stale display"),
        ),
        json!({"kind":"string","value":expected}),
        None,
    );
}

#[test]
fn numeric_aliases_cannot_duplicate_set_members_and_match_a_different_set() {
    let one = identified(input("int", json!("1"), "1"), "int");
    let boolean = identified(input("bool", json!(true), "True"), "bool");
    let duplicate = input("set", json!([one, boolean]), "{1}");
    let different = input("set", json!([one, input("int", json!("2"), "2")]), "{1, 2}");
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"item_in_list","items":[duplicate]}),
        different,
    ));
}

#[test]
fn duplicate_dict_keys_are_rejected_before_the_silent_absence_result() {
    let one = identified(input("int", json!("1"), "1"), "int");
    let one_float = identified(input("float", json!("1.0"), "1.0"), "float");
    let duplicate = input(
        "dict",
        json!([[one, text("first")], [one_float, text("second")]]),
        "{1: 'second'}",
    );
    let mut request = validate(
        preview(),
        json!({"kind":"item_in_list","items":[duplicate]}),
        text("unknown"),
    );
    request["none_on_unknown_unavailable"] = json!(true);
    expect_binding_rejection(request);
}

#[test]
fn a_set_rejects_an_unhashable_member_before_stringification() {
    let list = input("list", json!([]), "[]");
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"string"}),
        input("set", json!([list]), "{[]}"),
    ));
}

#[test]
fn a_dict_rejects_an_unhashable_key_inside_an_ordered_list() {
    let key = input("list", json!([]), "[]");
    let dict = input("dict", json!([[key, text("value")]]), "{[]: 'value'}");
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"list_of_strings"}),
        input("list", json!([dict]), "[{[]: 'value'}]"),
    ));
}

#[test]
fn a_set_can_contain_distinct_nans_but_not_the_same_nan_twice() {
    let first = identified(input("float", json!("nan"), "nan"), "first");
    let second = identified(input("float", json!("nan"), "nan"), "second");
    expect(
        validate(
            preview(),
            json!({"kind":"string"}),
            input("set", json!([first, second]), "{nan, nan}"),
        ),
        json!({"kind":"string","value":"{nan, nan}"}),
        None,
    );
    expect_binding_rejection(validate(
        preview(),
        json!({"kind":"string"}),
        input("set", json!([first, first]), "{nan}"),
    ));
}

#[test]
fn an_empty_enum_member_matches_directly_but_is_not_a_boolean_mapping() {
    let validator = json!({"kind":"enum","members":["","other"],"on":"","off":""});
    expect(
        validate(preview(), validator.clone(), text("")),
        json!({"kind":"enum_member","value":""}),
        None,
    );
    for (value, display) in [(true, "True"), (false, "False")] {
        let diagnostic =
            format!("Received invalid state: {display} for entity Test, expected one of , other");
        expect(
            validate(
                preview(),
                validator.clone(),
                input("bool", json!(value), display),
            ),
            json!({"kind":"null"}),
            Some(&diagnostic),
        );
    }
}

#[test]
fn unicode_decimal_text_uses_python_digit_and_separator_rules() {
    let validator = json!({"kind":"number","return_type":"float"});
    for value in ["١__٢", "²"] {
        let diagnostic =
            format!("Received invalid state: {value} for entity Test, expected a number");
        expect(
            validate(preview(), validator.clone(), text(value)),
            json!({"kind":"null"}),
            Some(&diagnostic),
        );
    }
    expect(
        validate(preview(), validator, text("١_٢.٥")),
        json!({"kind":"float","value":"12.5"}),
        None,
    );
    expect(
        validate(
            preview(),
            json!({"kind":"number","return_type":"int"}),
            text("١٢"),
        ),
        json!({"kind":"int","value":"12"}),
        None,
    );
}

#[test]
fn boolean_and_enum_strip_python_whitespace_before_matching() {
    expect(
        validate(
            preview(),
            json!({"kind":"boolean","as_false":["yes"]}),
            text("\u{1c}YeS\u{1f}"),
        ),
        json!({"kind":"bool","value":false}),
        None,
    );
    expect(
        validate(
            preview(),
            json!({"kind":"enum","members":["other"]}),
            text("\u{1c}OtHeR\u{1f}"),
        ),
        json!({"kind":"enum_member","value":"other"}),
        None,
    );
}

#[test]
fn a_url_authority_with_a_unicode_delimiter_cannot_produce_an_outcome() {
    let validator = json!({"kind":"url"});
    let valid = "https://example.test/path／segment";
    expect(
        validate(preview(), validator.clone(), text(valid)),
        json!({"kind":"string","value":valid}),
        None,
    );
    let ordinary_invalid = "https://example.test:no-port";
    let diagnostic =
        format!("Received invalid state: {ordinary_invalid} for entity Test, expected a url");
    expect(
        validate(preview(), validator.clone(), text(ordinary_invalid)),
        json!({"kind":"null"}),
        Some(&diagnostic),
    );
    // Stock urlparse raises for the authority rather than producing a validator outcome.
    expect_binding_rejection(validate(
        preview(),
        validator,
        text("https://example.test／path"),
    ));
}

fn expect_url_request_error(url: &str) {
    let request = validate(preview(), json!({"kind":"url"}), text(url));
    let request: Request = serde_json::from_value(request).expect("URL matches the request wire");
    let outcome = execute(request);
    assert!(
        matches!(outcome, Err(RequestError::Invalid(_))),
        "URL parser should reject {url}: {outcome:?}"
    );
}

#[test]
fn a_url_with_an_invalid_bracketed_host_is_a_request_error() {
    expect_url_request_error("https://[bad]");
}

#[test]
fn a_url_with_an_unclosed_host_bracket_is_a_request_error() {
    expect_url_request_error("https://[::1");
}

#[test]
fn a_url_with_a_closing_host_bracket_only_is_a_request_error() {
    expect_url_request_error("https://::1]");
}

#[test]
fn a_url_with_text_after_the_host_bracket_is_a_request_error() {
    expect_url_request_error("https://[::1]garbage");
}

#[test]
fn a_bad_port_on_a_valid_bracketed_host_is_an_ordinary_rejection() {
    let validator = json!({"kind":"url"});
    let valid = "https://[::1]:80";
    expect(
        validate(preview(), validator.clone(), text(valid)),
        json!({"kind":"string","value":valid}),
        None,
    );
    let invalid = "https://[::1]:no-port";
    expect(
        validate(preview(), validator, text(invalid)),
        json!({"kind":"null"}),
        Some("Received invalid state: https://[::1]:no-port for entity Test, expected a url"),
    );
}

fn expect_url_parser_error(url: &str, detail: &str) {
    let request = validate(preview(), json!({"kind":"url"}), text(url));
    let request = serde_json::from_value(request).expect("URL matches the request wire");
    assert_eq!(
        execute(request),
        Err(RequestError::Invalid(detail.into())),
        "URL: {url:?}",
    );
}

fn expect_url_ordinary_rejection(url: &str) {
    let diagnostic = format!("Received invalid state: {url} for entity Test, expected a url");
    expect(
        validate(preview(), json!({"kind":"url"}), text(url)),
        json!({"kind":"null"}),
        Some(&diagnostic),
    );
}

fn expect_accepted_url(url: &str) {
    expect(
        validate(preview(), json!({"kind":"url"}), text(url)),
        json!({"kind":"string","value":url}),
        None,
    );
}

#[test]
fn valid_ipvfuture_host_with_userinfo_brackets_reaches_scheme_policy() {
    expect_url_ordinary_rejection("ftp://[user]@v1.example");
}

#[test]
fn brackets_in_userinfo_do_not_hide_a_valid_ipvfuture_host() {
    expect_accepted_url("https://[user]@v1.example");
}

#[test]
fn a_bad_port_after_an_ipvfuture_host_with_userinfo_brackets_is_an_ordinary_rejection() {
    expect_url_ordinary_rejection("https://[user]@v1.example:no-port");
}

#[test]
fn balanced_userinfo_brackets_still_require_a_valid_bracketed_host() {
    expect_url_request_error("https://[user]@example.test");
}

#[test]
fn a_lone_bracket_in_userinfo_fails_even_with_a_valid_ipvfuture_host() {
    expect_url_request_error("https://[user@v1.example");
    expect_url_request_error("https://user]@v1.example");
}

#[test]
fn bracketed_ipv6_accepts_bracketed_userinfo_and_a_port() {
    expect_accepted_url("https://[user]@[::1]:443");
}

#[test]
fn bracketed_ipv6_rejects_text_before_the_opening_bracket_or_after_the_closing_bracket() {
    expect_url_request_error("https://[user]@extra[::1]:443");
    expect_url_request_error("https://[user]@[::1]extra:443");
}

#[test]
fn host_and_port_begin_after_the_last_at_sign() {
    expect_accepted_url("https://[a]@middle@v1.example:443");
}

#[test]
fn an_ipvfuture_name_before_the_last_at_sign_cannot_rescue_an_invalid_host() {
    expect_url_request_error("https://[a]@v1.example@example.test");
}

#[test]
fn the_host_can_end_at_authority_end_when_its_closing_bracket_is_in_userinfo() {
    expect_accepted_url("https://user]@[::1");
}

#[test]
fn a_host_without_an_opening_bracket_splits_on_colon_even_if_it_contains_a_closing_bracket() {
    expect_accepted_url("https://[user@v1.example]:443");
}

#[test]
fn malformed_authorities_raise_before_an_unsupported_scheme_is_rejected() {
    for url in ["ftp://[bad]", "https+more://[bad]"] {
        expect_url_parser_error(url, "URL authority contains an invalid bracketed host");
    }
    expect_url_ordinary_rejection("ftp://example.test/no-error");
    expect_url_ordinary_rejection("1ftp://[bad]");
}

#[test]
fn scheme_relative_authorities_are_parsed_before_the_missing_scheme_is_rejected() {
    expect_url_parser_error(
        "//[bad]",
        "URL authority contains an invalid bracketed host",
    );
    expect_url_ordinary_rejection("//example.test/relative");
}

#[test]
fn a_malformed_bracketed_authority_raises_before_unicode_and_port_checks() {
    expect_url_parser_error(
        "https://[::1]／suffix:no-port",
        "URL authority contains an invalid bracketed host",
    );
    expect_url_parser_error(
        "https://[bad]:no-port",
        "URL authority contains an invalid bracketed host",
    );
}

#[test]
fn unicode_authority_errors_raise_before_scheme_and_port_policy() {
    let detail = "URL authority contains invalid characters under NFKC normalization";
    expect_url_parser_error("ftp://name／wrong", detail);
    expect_url_parser_error("https://user＠name@[::1]:no-port", detail);
}

#[test]
fn interior_ascii_controls_reject_before_a_malformed_authority_can_raise() {
    for url in [
        "https://[bad]\t/path",
        "ftp://[bad]\0/path",
        "https://[bad]\x7f/path",
    ] {
        expect_url_ordinary_rejection(url);
    }
}

#[test]
fn surrounding_whitespace_is_trimmed_before_control_character_rejection() {
    let url = "https://[::1]:80";
    expect(
        validate(
            preview(),
            json!({"kind":"url"}),
            text("\thttps://[::1]:80\r\n"),
        ),
        json!({"kind":"string","value":url}),
        None,
    );
    expect_url_parser_error(
        "\thttps://[bad]/\u{1f}",
        "URL authority contains an invalid bracketed host",
    );
}
