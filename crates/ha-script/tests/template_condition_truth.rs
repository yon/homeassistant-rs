use std::sync::Arc;

use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};

const EVENT: &str = "truth_probe";

fn mark(label: &str) -> Value {
    json!({"event": EVENT, "event_data": {"label": label}})
}

async fn run(
    mut actions: Vec<Value>,
    gate: Value,
) -> (ScriptExecutorResult<Option<Value>>, Vec<String>) {
    let events = Arc::new(EventBus::new());
    let mut received = events.subscribe(EVENT);
    let states = Arc::new(StateStore::new(events.clone()));
    let executor = ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let mut ctx = ExecutionContext::new();
    ctx.set_var("gate", gate);
    actions.push(mark("after"));
    let result = executor.execute(&actions, &mut ctx).await;
    let labels = (0..received.len())
        .map(|_| {
            let event = received.try_recv().expect("marker must be available");
            event.data["label"]
                .as_str()
                .expect("marker label")
                .to_owned()
        })
        .collect();
    (result, labels)
}

#[tokio::test]
async fn nested_if_with_a_non_true_shorthand_template_takes_else() {
    let (result, labels) = run(
        vec![json!({
            "if": {"and": ["{{ 'ready' }}"]},
            "then": [mark("then")],
            "else": [mark("else")],
        })],
        Value::Null,
    )
    .await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(labels, ["else", "after"]);
}

#[tokio::test]
async fn scalar_if_uses_the_reassigned_variable_and_requires_true() {
    let branch = json!({
        "if": "{{ gate }}",
        "then": [mark("then")],
        "else": [mark("else")],
    });
    for (initial, current, expected) in [
        (json!("ready"), json!(true), "then"),
        (json!(true), json!("ready"), "else"),
    ] {
        let (result, labels) = run(
            vec![json!({"variables": {"gate": current}}), branch.clone()],
            initial,
        )
        .await;
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(labels, [expected, "after"], "updated gate: {current}");
    }
}

#[tokio::test]
async fn choose_skips_non_true_scalar_and_uses_the_next_match_or_default() {
    let choose = json!({
        "choose": [
            {"conditions": "{{ 'ready' }}", "sequence": [mark("first")]},
            {"conditions": {"and": ["{{ gate }}"]}, "sequence": [mark("second")]},
        ],
        "default": [mark("default")],
    });
    let (matching, matched_labels) = run(vec![choose.clone()], json!(" TrUe ")).await;
    let (unmatched, default_labels) = run(vec![choose], json!(false)).await;
    assert!(
        matching.is_ok() && unmatched.is_ok(),
        "{matching:?}, {unmatched:?}"
    );
    assert_eq!(
        [matched_labels, default_labels],
        [["second", "after"], ["default", "after"]],
    );
}

#[tokio::test]
async fn non_true_shorthand_condition_step_stops_before_the_following_action() {
    let step = json!({"condition": "{{ gate }}"});
    let (matched, matched_labels) = run(vec![step.clone()], json!(true)).await;
    assert!(matched.is_ok(), "{matched:?}");
    assert_eq!(matched_labels, ["after"]);

    let (unmatched, unmatched_labels) = run(vec![step], json!("ready")).await;
    assert!(
        matches!(unmatched, Err(ScriptExecutorError::ConditionFailed)) && unmatched_labels.is_empty(),
        "expected the checked condition to stop execution, got {unmatched:?}, events={unmatched_labels:?}",
    );
}
