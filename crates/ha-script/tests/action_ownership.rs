use ha_core::{Event, SupportsResponse};
use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::broadcast::error::TryRecvError;

const EVENT: &str = "script_action_ownership_probe";

async fn run(
    action: Value,
) -> (
    ScriptExecutorResult<Option<Value>>,
    ExecutionContext,
    Vec<Value>,
) {
    let events = Arc::new(EventBus::new());
    let mut receiver = events.subscribe(EVENT);
    let states = Arc::new(StateStore::new(events.clone()));
    let services = Arc::new(ServiceRegistry::new());
    let scene_events = events.clone();
    services.register(
        "scene",
        "turn_on",
        move |call| {
            let events = scene_events.clone();
            async move {
                events.fire(Event::new(EVENT, call.service_data, call.context));
                Ok(None)
            }
        },
        None,
        SupportsResponse::None,
    );
    let executor = ScriptExecutor::new(
        states.clone(),
        services,
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let mut ctx = ExecutionContext::new();
    let result = executor
        .execute(&[action, json!({"variables": {"after": true}})], &mut ctx)
        .await;
    let mut delivered = Vec::new();
    loop {
        match receiver.try_recv() {
            Ok(event) => delivered.push(event.data.clone()),
            Err(TryRecvError::Empty) => break,
            Err(error) => panic!("event listener lost its observations: {error}"),
        }
    }
    (result, ctx, delivered)
}

async fn assert_invalid_without_effects(action: Value) {
    let (result, ctx, delivered) = run(action.clone()).await;
    let after = ctx.get_var("after");
    let foreign = ctx.get_var("foreign");
    assert!(
        matches!(result, Err(ScriptExecutorError::InvalidAction(_)))
            && delivered.is_empty()
            && after.is_none()
            && foreign.is_none()
            && ctx.wait.is_none(),
        "expected rejection before effects for {action}: {result:?}, events={delivered:?}, \
         after={after:?}, foreign={foreign:?}, waited={}",
        ctx.wait.is_some(),
    );
}

#[tokio::test]
async fn event_cannot_run_in_place_of_a_false_if_when_event_is_written_first() {
    let source = r#"{"event":"script_action_ownership_probe","if":{"or":[]},"then":[]}"#;
    assert_invalid_without_effects(serde_json::from_str(source).unwrap()).await;
}

#[tokio::test]
async fn event_cannot_run_in_place_of_a_false_if_when_if_is_written_first() {
    let source = r#"{"if":{"or":[]},"then":[],"event":"script_action_ownership_probe"}"#;
    assert_invalid_without_effects(serde_json::from_str(source).unwrap()).await;
}

#[tokio::test]
async fn event_cannot_run_in_place_of_a_nonmatching_choose() {
    assert_invalid_without_effects(json!({
        "event": EVENT,
        "choose": [{"conditions": {"or": []}, "sequence": []}],
    }))
    .await;
}

#[tokio::test]
async fn choose_rejects_another_branch_action_before_running_its_choice() {
    assert_invalid_without_effects(json!({
        "choose": [{"conditions": [], "sequence": [{"event": EVENT}]}],
        "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn delay_cannot_discard_an_if() {
    assert_invalid_without_effects(json!({
        "delay": {"seconds": 0}, "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn wait_template_cannot_discard_an_if() {
    assert_invalid_without_effects(json!({
        "wait_template": "{{ true }}", "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn scene_rejects_an_if_before_attempting_service_dispatch() {
    assert_invalid_without_effects(json!({
        "scene": "scene.reading", "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn repeat_cannot_enter_its_body_when_it_has_a_competing_if() {
    assert_invalid_without_effects(json!({
        "repeat": {"count": 1, "sequence": [{"event": EVENT}]},
        "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn wait_for_trigger_cannot_discard_an_if() {
    assert_invalid_without_effects(json!({
        "wait_for_trigger": [], "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn variables_cannot_discard_an_if() {
    assert_invalid_without_effects(json!({
        "variables": {"foreign": true}, "if": {"or": []}, "then": [],
    }))
    .await;
}

#[tokio::test]
async fn valid_event_delivers_once_and_keeps_action_like_payload_keys() {
    let data = json!({"if": "event data", "choose": "also event data"});
    let (result, ctx, delivered) = run(json!({"event": EVENT, "event_data": data})).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(delivered, vec![data]);
    assert_eq!(ctx.get_var("after"), Some(&json!(true)));
}

#[tokio::test]
async fn valid_false_if_skips_its_event_and_allows_the_following_action() {
    let (result, ctx, delivered) = run(json!({
        "if": {"or": []}, "then": [{"event": EVENT}],
    }))
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert!(delivered.is_empty(), "{delivered:?}");
    assert_eq!(ctx.get_var("after"), Some(&json!(true)));
}

#[tokio::test]
async fn disabled_device_condition_keeps_its_legal_device_id_option() {
    let (result, ctx, delivered) = run(json!({
        "condition": "device", "device_id": "fixture-device", "domain": "sensor",
        "type": "is_power", "entity_id": "sensor.power", "below": "15", "enabled": false,
    }))
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert!(delivered.is_empty(), "{delivered:?}");
    assert_eq!(ctx.get_var("after"), Some(&json!(true)));
}
