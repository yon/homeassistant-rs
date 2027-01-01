use ha_core::Context;
use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::broadcast::error::TryRecvError;

const EVENT: &str = "temporal_guard_probe";

fn effect(arm: &str) -> Value {
    json!({"event":EVENT,"event_data":{"arm":arm}})
}

async fn run(guard: Value) -> (ScriptExecutorResult<Option<Value>>, Vec<Value>) {
    let events = Arc::new(EventBus::new());
    let mut receiver = events.subscribe(EVENT);
    let states = Arc::new(StateStore::new(events.clone()));
    // Seed a synthetic sun entity so a missing bound cannot pass by accident
    // because the evaluator stopped at a missing entity.
    states.set(
        "sun.sun".parse().unwrap(),
        "above_horizon",
        [("next_rising".into(), json!("2000-01-01T06:00:00Z"))].into(),
        Context::default(),
    );
    let executor = ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let result = executor
        .execute(
            &[
                json!({"if":{"and":[guard]},"then":[effect("then")],"else":[effect("else")]}),
                effect("following"),
            ],
            &mut ExecutionContext::new(),
        )
        .await;
    let mut effects = Vec::new();
    loop {
        match receiver.try_recv() {
            Ok(event) => effects.push(event.data.clone()),
            Err(TryRecvError::Empty) => break,
            Err(error) => panic!("event observations lost: {error}"),
        }
    }
    (result, effects)
}

async fn assert_arms(guard: Value, arm: &str) {
    let (result, effects) = run(guard).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(effects, [json!({"arm":arm}), json!({"arm":"following"})]);
}

#[tokio::test]
async fn omitted_or_selected_weekdays_keep_the_valid_branch() {
    assert_arms(json!({"condition":"time","after":"00:00"}), "then").await;
    assert_arms(
        json!({"condition":"time","weekday":["mon","tue","wed","thu","fri","sat","sun"]}),
        "then",
    )
    .await;
}

#[tokio::test]
async fn empty_weekdays_take_the_else_arm_and_continue() {
    assert_arms(json!({"condition":"time","weekday":[]}), "else").await;
}

async fn assert_sun_rejected_without_effects(guard: Value) {
    let (result, effects) = run(guard).await;
    assert!(
        matches!(result, Err(ScriptExecutorError::InvalidAction(_))) && effects.is_empty(),
        "expected invalid action and zero effects, got {result:?}, effects={effects:?}"
    );
}

#[tokio::test]
async fn sun_without_a_bound_is_rejected_before_any_effect() {
    assert_sun_rejected_without_effects(json!({"condition":"sun"})).await;
}

#[tokio::test]
async fn sun_offset_without_a_bound_is_rejected_before_any_effect() {
    assert_sun_rejected_without_effects(json!({"condition":"sun","after_offset":"-00:10:00"}))
        .await;
}

#[tokio::test]
async fn sun_guard_with_a_passed_sunrise_still_runs() {
    assert_arms(json!({"condition":"sun","after":"sunrise"}), "then").await;
}
