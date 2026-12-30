use super::*;
use crate::executor::{ExecutionContext, ScriptExecutor, ScriptExecutorError};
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

fn executor() -> ScriptExecutor {
    let events = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(events.clone()));
    ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    )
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
