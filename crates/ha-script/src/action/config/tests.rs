use super::*;
use serde_json::json;

#[test]
fn condition_actions_are_normalized_without_reinterpreting_custom_options() {
    let state = json!({"condition":"state","entity_id":"light.a","state":"on"});
    let canonical = json!({"condition":"state","entity_id":["light.a"],"state":"on","match":"all"});
    let custom = json!({"condition":"light.is_on","or":[state]});
    let input = json!([{"condition":[state]},{"or":[state]},custom]);
    assert_eq!(
        json!(normalize_script(&input).unwrap()),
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
    let Err(ConfigError::Invalid(errors)) = normalize_script(&input) else {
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
    let Err(ConfigError::Invalid(errors)) = normalize_script(&input) else {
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
    let result = normalize_script(&input);
    assert!(
        matches!(&result, Err(ConfigError::Unsupported { path, .. }) if json!(path) == json!([0,"else",0])),
        "{result:?}"
    );
}
