use ha_core::Context;
use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::broadcast::error::TryRecvError;

const EVENT: &str = "state_guard_admission_probe";

fn state_guard(state: &str, regex: Option<bool>) -> Value {
    let mut state = json!({"condition": "state", "entity_id": "sensor.status", "state": state});
    if let Some(regex) = regex {
        state["match_regex"] = json!(regex);
    }
    json!({"and": [state]})
}

fn mark(branch: &str) -> Value {
    json!({"event": EVENT, "event_data": {"branch": branch}})
}

async fn run(action: Value) -> (ScriptExecutorResult<Option<Value>>, Vec<Value>) {
    let events = Arc::new(EventBus::new());
    let mut receiver = events.subscribe(EVENT);
    let states = Arc::new(StateStore::new(events.clone()));
    states.set(
        "sensor.status".parse().unwrap(),
        "running_fast",
        Default::default(),
        Context::new(),
    );
    let executor = ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let result = executor
        .execute(&[action, mark("after")], &mut ExecutionContext::new())
        .await;
    let mut delivered = Vec::new();
    loop {
        match receiver.try_recv() {
            Ok(event) => delivered.push(event.data["branch"].clone()),
            Err(TryRecvError::Empty) => break,
            Err(error) => panic!("cannot inspect delivered events: {error}"),
        }
    }
    (result, delivered)
}

async fn assert_rejected_before_effects(action: Value) {
    let (result, delivered) = run(action).await;
    assert!(
        matches!(&result, Err(ScriptExecutorError::InvalidAction(detail)) if detail.contains("match_regex")) && delivered.is_empty(),
        "the unsupported nested guard must reject the script before branch or continuation events, got {result:?}, events={delivered:?}",
    );
}

#[tokio::test]
async fn if_cannot_execute_a_nested_state_regex_guard() {
    assert_rejected_before_effects(json!({
        "if": state_guard("running.*", Some(true)), "then": [mark("then")], "else": [mark("else")],
    }))
    .await;
}

#[tokio::test]
async fn choose_cannot_admit_the_unknown_key_even_when_its_value_is_false() {
    assert_rejected_before_effects(json!({
        "choose": [{"conditions": state_guard("running_fast", Some(false)), "sequence": [mark("choice")]}],
        "default": [mark("default")],
    })).await;
}

#[tokio::test]
async fn checked_state_guards_keep_literal_matching_and_normal_branch_execution() {
    for (state, branch) in [("running_fast", "then"), ("running.*", "else")] {
        let (result, delivered) = run(json!({
            "if": state_guard(state, None), "then": [mark("then")], "else": [mark("else")],
        }))
        .await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(delivered, [json!(branch), json!("after")]);
    }
}
