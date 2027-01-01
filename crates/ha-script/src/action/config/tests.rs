use super::*;
use crate::executor::{
    ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult,
};
use ha_core::Context;
use ha_event_bus::EventBus;
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::json;
use std::sync::Arc;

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
fn script_normalization_reports_the_competing_if_fields_before_event_support() {
    let input = json!([{"event":"script_action_ownership_probe","if":{"or":[]},"then":[]}]);
    let Err(ConfigError::Invalid(errors)) = normalize_script(&input) else {
        panic!("expected both foreign options to be rejected by the event schema");
    };
    assert_eq!(
        json!(errors),
        json!([
            {"path":[0,"if"],"message":"not a valid option","code":"extra_keys_not_allowed"},
            {"path":[0,"then"],"message":"not a valid option","code":"extra_keys_not_allowed"}
        ])
    );
}

#[test]
fn generic_device_action_keeps_open_integration_fields_without_becoming_an_if() {
    let action = json!({
        "device_id": "fixture-device", "domain": "light", "if": {"or": []}, "then": [],
    });
    assert!(matches!(
        normalize_script(&action),
        Err(ConfigError::Unsupported { path, feature })
            if path.is_empty() && feature == "script action schema outside condition validation"
    ));
    assert_eq!(
        executable_action(&action).unwrap_err(),
        "selected script action has no native executor"
    );
}

fn executor() -> ScriptExecutor {
    executor_with_states(&[])
}

fn executor_with_states(initial: &[(&str, &str)]) -> ScriptExecutor {
    let events = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(events.clone()));
    for &(entity, state) in initial {
        states.set(
            entity.parse().unwrap(),
            state,
            Default::default(),
            Context::new(),
        );
    }
    ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    )
}

async fn run_before_assignment(
    condition: Value,
    initial: &[(&str, &str)],
) -> (ScriptExecutorResult<Option<Value>>, Option<Value>) {
    let actions = [condition, json!({"variables":{"ran":true}})];
    let mut context = ExecutionContext::new();
    let result = executor_with_states(initial)
        .execute(&actions, &mut context)
        .await;
    (result, context.get_var("ran").cloned())
}

fn assert_invalid_before_assignment(
    outcome: (ScriptExecutorResult<Option<Value>>, Option<Value>),
    diagnostic: &str,
) {
    let (result, ran) = outcome;
    assert!(
        matches!(&result, Err(ScriptExecutorError::InvalidAction(message))
            if message.contains("Invalid condition configuration") && message.contains(diagnostic))
            && ran.is_none(),
        "expected invalid condition ({diagnostic}); result={result:?}, ran={ran:?}"
    );
}

#[tokio::test]
async fn direct_numeric_state_without_a_bound_cannot_run_the_following_action() {
    let condition = json!({"condition":"numeric_state","entity_id":"sensor.power"});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("sensor.power", "20")]).await,
        "at least one of",
    );
}

#[tokio::test]
async fn numeric_state_inside_shorthand_and_cannot_run_without_a_bound() {
    let condition = json!({"and":[{"condition":"numeric_state","entity_id":"sensor.power"}]});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("sensor.power", "20")]).await,
        "at least one of",
    );
}

#[tokio::test]
async fn valid_numeric_bounds_still_decide_whether_the_following_action_runs() {
    let matches = json!({"condition":"numeric_state","entity_id":"sensor.power","above":15});
    let boundary =
        json!({"and":[{"condition":"numeric_state","entity_id":"sensor.power","below":20}]});
    let initial = [("sensor.power", "20")];
    let (result, ran) = run_before_assignment(matches, &initial).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(ran, Some(json!(true)));
    let (result, ran) = run_before_assignment(boundary, &initial).await;
    assert!(
        matches!(result, Err(ScriptExecutorError::ConditionFailed)) && ran.is_none(),
        "bound equality must stop the script: {result:?}, ran={ran:?}"
    );
}

#[tokio::test]
async fn numeric_condition_action_rejects_a_foreign_action_key() {
    let condition = json!({"condition":"numeric_state","entity_id":"sensor.power","above":15,
        "variables":{"foreign":true}});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("sensor.power", "20")]).await,
        "not a valid option",
    );
}

#[tokio::test]
async fn numeric_condition_action_rejects_a_threshold_from_the_wrong_domain() {
    let condition =
        json!({"condition":"numeric_state","entity_id":"sensor.power","below":"light.limit"});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("sensor.power", "20"), ("light.limit", "30")]).await,
        "expected float",
    );
}

#[tokio::test]
async fn valid_disabled_timed_condition_is_skipped_before_following_actions() {
    let mut condition = json!({"condition":"state","entity_id":"light.a","state":"on",
        "for":"00:00:01","enabled":true});
    let initial = [("light.a", "on")];
    let (active, active_ran) = run_before_assignment(condition.clone(), &initial).await;
    assert!(
        matches!(&active, Err(ScriptExecutorError::InvalidAction(message)) if message.contains("state duration"))
            && active_ran.is_none(),
        "active timing must stay blocked: {active:?}, ran={active_ran:?}"
    );

    condition["enabled"] = json!(false);
    let (disabled, disabled_ran) = run_before_assignment(condition, &initial).await;
    assert!(
        disabled.is_ok() && disabled_ran == Some(json!(true)),
        "disabled timing must be skipped: {disabled:?}, ran={disabled_ran:?}"
    );
}

#[tokio::test]
async fn disabled_timed_condition_must_still_have_a_valid_duration() {
    let condition = json!({"condition":"state","entity_id":"light.a","state":"on",
        "for":"-00:00:01","enabled":false});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("light.a", "on")]).await,
        "\"for\"",
    );
}

#[tokio::test]
async fn disabling_a_timed_condition_does_not_make_attribute_timing_valid() {
    let condition = json!({"condition":"state","entity_id":"light.a","state":"on",
        "attribute":"mode","for":"00:00:01","enabled":false});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("light.a", "on")]).await,
        "Cannot use 'for' with an attribute",
    );
}

#[tokio::test]
async fn single_entity_match_any_uses_the_actual_state() {
    let condition = json!({"condition":"state","entity_id":"light.a","state":"on","match":"any"});
    let (on, on_ran) = run_before_assignment(condition.clone(), &[("light.a", "on")]).await;
    let (off, off_ran) = run_before_assignment(condition, &[("light.a", "off")]).await;
    assert!(
        on.is_ok()
            && on_ran == Some(json!(true))
            && matches!(off, Err(ScriptExecutorError::ConditionFailed))
            && off_ran.is_none(),
        "match: any must follow the state: on={on:?}, ran={on_ran:?}; off={off:?}, ran={off_ran:?}"
    );
}

#[tokio::test]
async fn disabled_match_any_does_not_evaluate_a_false_condition() {
    let condition = json!({"condition":"state","entity_id":["light.a","light.b"],"state":"on",
        "match":"any","enabled":false});
    let (result, ran) =
        run_before_assignment(condition, &[("light.a", "off"), ("light.b", "off")]).await;
    assert!(
        result.is_ok() && ran == Some(json!(true)),
        "disabled matching must be skipped: {result:?}, ran={ran:?}"
    );
}

#[tokio::test]
async fn disabled_match_any_must_still_validate_the_required_state() {
    let condition =
        json!({"condition":"state","entity_id":"light.a","match":"any","enabled":false});
    assert_invalid_before_assignment(
        run_before_assignment(condition, &[("light.a", "on")]).await,
        "required key not provided",
    );
}

#[tokio::test]
async fn script_executor_runs_a_list_condition_before_following_actions() {
    let actions = [json!({"condition":[]}), json!({"variables":{"ran":true}})];
    let mut context = ExecutionContext::new();
    executor().execute(&actions, &mut context).await.unwrap();
    assert_eq!(context.get_var("ran"), Some(&json!(true)));
}

#[tokio::test]
async fn script_executor_stops_on_a_valid_false_condition_before_following_actions() {
    let actions = [json!({"or":[]}), json!({"variables":{"ran":true}})];
    let mut context = ExecutionContext::new();
    let result = executor().execute(&actions, &mut context).await;
    assert_eq!(context.get_var("ran"), None);
    assert!(
        matches!(result, Err(ScriptExecutorError::ConditionFailed)),
        "{result:?}"
    );
}

#[tokio::test]
async fn script_executor_rejects_mixed_delay_and_condition_before_following_actions() {
    let actions = [
        json!({"delay":"00:00:00","or":[]}),
        json!({"variables":{"ran":true}}),
    ];
    let mut context = ExecutionContext::new();
    let error = executor()
        .execute(&actions, &mut context)
        .await
        .unwrap_err();
    assert!(
        matches!(error,ScriptExecutorError::InvalidAction(message) if message.contains("not a valid option"))
    );
    assert_eq!(context.get_var("ran"), None);
}

#[test]
fn device_condition_owns_device_id_and_sequence_options() {
    // From pinned test_script_parallel_branches[device_condition_with_sequence_key].
    let input = json!([{"condition":"device","device_id":"x","domain":"light","sequence":[{"event":"foo"}]}]);
    assert_eq!(
        json!(normalize_script(&input).unwrap()),
        json!({"value":input,"templates":[]})
    );
}

#[test]
fn dotted_custom_condition_owns_its_service_option() {
    let input = json!([{"condition":"light.is_on","service":"light.turn_on"}]);
    assert_eq!(
        json!(normalize_script(&input).unwrap()),
        json!({"value":input,"templates":[]})
    );
}

#[test]
fn wait_template_still_owns_the_action_before_a_logical_key() {
    let input = json!([{"wait_template":"{{ true }}","or":[]}]);
    let Err(ConfigError::Invalid(errors)) = normalize_script(&input) else {
        panic!("expected the wait action to reject the logical key");
    };
    assert_eq!(
        json!(errors),
        json!([{"path":[0,"or"],"message":"not a valid option","code":"extra_keys_not_allowed"}])
    );
}

#[tokio::test]
async fn unchecked_device_condition_cannot_allow_the_following_action() {
    let actions = [
        json!({"condition":"device","device_id":"x","domain":"light","type":"is_on"}),
        json!({"variables":{"ran":true}}),
    ];
    let mut context = ExecutionContext::new();
    let result = executor().execute(&actions, &mut context).await;
    assert_eq!(context.get_var("ran"), None);
    assert!(
        matches!(&result, Err(ScriptExecutorError::ActionError(message)) if message.contains("device condition")),
        "{result:?}"
    );
}

#[tokio::test]
async fn script_does_not_run_past_an_unenforced_state_duration() {
    let actions = [
        json!({"condition":"state","entity_id":"light.a","state":"on","for":{"seconds":1}}),
        json!({"variables":{"ran":true}}),
    ];
    let mut context = ExecutionContext::new();
    let result = executor().execute(&actions, &mut context).await;
    assert_eq!(context.get_var("ran"), None);
    assert!(
        matches!(&result,Err(ScriptExecutorError::InvalidAction(message)) if message.contains("state duration")),
        "{result:?}"
    );
}

#[tokio::test]
async fn mixed_repeat_modes_cannot_discard_the_while_condition() {
    let actions = [
        json!({"repeat":{"count":1,"while":[{"or":[]}],"sequence":[{"variables":{"body_ran":true}}]}}),
        json!({"variables":{"following_ran":true}}),
    ];
    let mut context = ExecutionContext::new();
    let result = executor().execute(&actions, &mut context).await;
    let body_ran = context.get_var("body_ran");
    let following_ran = context.get_var("following_ran");
    assert!(
        matches!(&result, Err(ScriptExecutorError::InvalidAction(_)))
            && body_ran.is_none()
            && following_ran.is_none(),
        "mixed modes accepted or executed: {result:?}; body={body_ran:?}; following={following_ran:?}"
    );
}
