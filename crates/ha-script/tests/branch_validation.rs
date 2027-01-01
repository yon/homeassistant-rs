use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::Arc;

fn mark(branch: &str) -> Value {
    json!({"variables": {"branch": branch}})
}

async fn run(action: Value, gate: bool) -> (ScriptExecutorResult<Option<Value>>, ExecutionContext) {
    let events = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(events.clone()));
    let executor = ScriptExecutor::new(
        states.clone(),
        Arc::new(ServiceRegistry::new()),
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let mut ctx = ExecutionContext::new();
    ctx.set_var("gate", json!(gate));
    let result = executor
        .execute(&[action, json!({"variables": {"after": true}})], &mut ctx)
        .await;
    (result, ctx)
}

async fn assert_rejected(action: Value) {
    let (result, ctx) = run(action, true).await;
    assert!(
        matches!(result, Err(ScriptExecutorError::InvalidAction(_)))
            && ctx.get_var("branch").is_none()
            && ctx.get_var("after").is_none(),
        "expected rejection before execution, got {result:?}, branch={:?}, after={:?}",
        ctx.get_var("branch"),
        ctx.get_var("after"),
    );
}

async fn assert_branch(action: Value, gate: bool, expected: Option<&str>) {
    let (result, ctx) = run(action, gate).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(
        ctx.get_var("branch"),
        expected.map(|branch| json!(branch)).as_ref()
    );
    assert_eq!(ctx.get_var("after"), Some(&json!(true)));
}

#[tokio::test]
async fn if_rejects_plain_text_instead_of_taking_a_branch() {
    assert_rejected(json!({
        "if": "plain text",
        "then": [mark("then")],
        "else": [mark("else")],
    }))
    .await;
}

#[tokio::test]
async fn choose_rejects_plain_text_instead_of_taking_a_branch() {
    assert_rejected(json!({
        "choose": [{"conditions": "plain text", "sequence": [mark("choice")]}],
        "default": [mark("default")],
    }))
    .await;
}

#[tokio::test]
async fn if_rejects_a_competing_sequence_before_either_action_runs() {
    assert_rejected(json!({
        "if": {"and": []},
        "then": [mark("then")],
        "sequence": [mark("competing sequence")],
    }))
    .await;
}

#[tokio::test]
async fn choose_does_not_treat_missing_conditions_as_an_empty_list() {
    assert_branch(
        json!({
            "choose": [{"conditions": [], "sequence": [mark("choice")]}],
            "default": [mark("default")],
        }),
        true,
        Some("choice"),
    )
    .await;
    assert_rejected(json!({
        "choose": [{"sequence": [mark("choice")]}],
        "default": [mark("default")],
    }))
    .await;
}

#[tokio::test]
async fn choose_checks_template_syntax_even_after_a_matching_choice() {
    assert_rejected(json!({
        "choose": [
            {"conditions": {"and": []}, "sequence": [mark("first")]},
            {"conditions": "{{ gate + }}", "sequence": [mark("second")]},
        ],
        "default": [mark("default")],
    }))
    .await;
}

#[tokio::test]
async fn if_dynamic_condition_uses_the_current_variables_for_both_arms() {
    let action = json!({
        "if": "{{ gate }}",
        "then": [mark("then")],
        "else": [mark("else")],
    });
    assert_branch(action.clone(), true, Some("then")).await;
    assert_branch(action, false, Some("else")).await;
}

#[tokio::test]
async fn choose_dynamic_condition_can_match_or_fall_back_to_default() {
    let action = json!({
        "choose": [{"conditions": "{{ gate }}", "sequence": [mark("choice")]}],
        "default": [mark("default")],
    });
    assert_branch(action.clone(), true, Some("choice")).await;
    assert_branch(action, false, Some("default")).await;
}

#[tokio::test]
async fn if_keeps_shorthand_and_metadata_including_the_enabled_flag() {
    let mut action = json!({
        "alias": "Check the guard",
        "note": "Shown only in the editor",
        "continue_on_error": false,
        "enabled": true,
        "if": {"or": []},
        "then": [mark("then")],
        "else": [mark("else")],
    });
    assert_branch(action.clone(), true, Some("else")).await;
    action["enabled"] = json!(false);
    assert_branch(action, true, None).await;
}

#[tokio::test]
async fn choose_keeps_ordered_shorthand_and_allows_choice_metadata() {
    assert_branch(
        json!({
            "alias": "Pick a branch",
            "note": "Choose editor note",
            "continue_on_error": false,
            "enabled": true,
            "choose": [
                {"conditions": {"or": []}, "sequence": [mark("first")]},
                {
                    "alias": "Second choice",
                    "note": "Choice editor note",
                    "conditions": [{"and": []}],
                    "sequence": [mark("second")],
                },
                {"conditions": [], "sequence": [mark("third")]},
            ],
            "default": [mark("default")],
        }),
        true,
        Some("second"),
    )
    .await;
}

fn timed_state_guard() -> Value {
    json!({"condition": "state", "entity_id": "light.a", "state": "on", "for": "00:00:01"})
}

fn timed_if(enabled: bool) -> Value {
    json!({
        "enabled": enabled,
        "if": timed_state_guard(),
        "then": [mark("then")],
        "else": [mark("else")],
    })
}

fn timed_choose(enabled: bool) -> Value {
    json!({
        "enabled": enabled,
        "choose": [{"conditions": [timed_state_guard()], "sequence": [mark("choice")]}],
        "default": [mark("default")],
    })
}

#[tokio::test]
async fn disabled_if_validates_a_timed_guard_without_requiring_an_evaluator() {
    assert_branch(timed_if(false), true, None).await;
}

#[tokio::test]
async fn disabled_choose_validates_a_timed_guard_without_requiring_an_evaluator() {
    assert_branch(timed_choose(false), true, None).await;
}

#[tokio::test]
async fn active_branches_cannot_ignore_an_unsupported_timed_guard() {
    assert_active_timing_stays_unsupported(timed_if(true)).await;
    assert_active_timing_stays_unsupported(timed_choose(true)).await;
}

async fn assert_active_timing_stays_unsupported(action: Value) {
    let (result, ctx) = run(action, true).await;
    assert!(
        matches!(&result, Err(ScriptExecutorError::InvalidAction(message))
            if message.contains("state duration"))
            && ctx.get_var("branch").is_none()
            && ctx.get_var("after").is_none(),
        "active duration must not be ignored: {result:?}, branch={:?}, after={:?}",
        ctx.get_var("branch"),
        ctx.get_var("after"),
    );
}

#[tokio::test]
async fn disabled_if_still_rejects_an_invalid_duration() {
    let mut guard = timed_state_guard();
    guard["for"] = json!("-00:00:01");
    assert_rejected(json!({
        "enabled": false, "if": guard, "then": [mark("then")], "else": [mark("else")],
    }))
    .await;
}

#[tokio::test]
async fn disabled_choose_still_checks_the_guard_in_each_choice() {
    let mut guard = timed_state_guard();
    guard.as_object_mut().unwrap().remove("state");
    assert_rejected(json!({
        "enabled": false,
        "choose": [
            {"conditions": [], "sequence": [mark("first")]},
            {"conditions": [guard], "sequence": [mark("second")]},
        ],
        "default": [mark("default")],
    }))
    .await;
}
