use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::broadcast::error::TryRecvError;

const EVENT: &str = "branch_depth_probe";

fn nest(count: usize, initial: Value, wrap: impl Fn(Value) -> Value) -> Value {
    (0..count).fold(initial, |value, _| wrap(value))
}

async fn run_untaken(guard: Value, body: Value, rejected_at: Option<&str>) {
    let events = Arc::new(EventBus::new());
    let mut receiver = events.subscribe(EVENT);
    let states = Arc::new(StateStore::new(events.clone()));
    let executor = ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let result = executor
        .execute(
            &[json!({"if": guard, "then": [{"event": EVENT}], "else": body})],
            &mut ExecutionContext::new(),
        )
        .await;
    if let Some(path) = rejected_at {
        assert!(
            matches!(&result, Err(ScriptExecutorError::InvalidAction(message))
                if message.contains(path) && message.contains("nesting exceeds")),
            "expected depth rejection at {path}, got {result:?}"
        );
        assert!(matches!(receiver.try_recv(), Err(TryRecvError::Empty)));
    } else {
        assert!(
            result.is_ok(),
            "admission rejected shallow input: {result:?}"
        );
        assert!(receiver.try_recv().is_ok(), "no selected-arm event");
    }
}

#[tokio::test]
async fn depth_is_bounded_before_decoding_an_untaken_action_body() {
    let body = |depth| {
        nest(
            depth,
            json!({"event": EVENT}),
            |step| json!({"sequence": [step]}),
        )
    };
    run_untaken(json!({"and": []}), json!([body(12)]), None).await;
    run_untaken(json!({"and": []}), json!([body(40)]), Some("else")).await;
}

#[tokio::test]
async fn depth_is_bounded_before_decoding_a_guard_tree() {
    let guard = |depth| nest(depth, json!({"and": []}), |child| json!({"and": [child]}));
    run_untaken(guard(12), json!([]), None).await;
    run_untaken(guard(40), json!([]), Some("if")).await;
}
