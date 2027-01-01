use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::broadcast::error::TryRecvError;

const EVENT: &str = "branch_admission_probe";
const CASES: &str = include_str!("fixtures/branch_admission.jsonl");

#[derive(Deserialize)]
struct Case {
    group: String,
    name: String,
    action: Value,
    events: Option<Vec<String>>,
    gate: bool,
}

async fn check(group: &str) {
    let mut mismatches = Vec::new();
    let mut observed_cases = 0;
    for case in CASES
        .lines()
        .map(|line| serde_json::from_str::<Case>(line).unwrap())
    {
        if case.group != group {
            continue;
        }
        observed_cases += 1;
        let events = Arc::new(EventBus::new());
        let mut receiver = events.subscribe(EVENT);
        let states = Arc::new(StateStore::new(events.clone()));
        let executor = ScriptExecutor::new(
            states.clone(),
            Arc::new(ServiceRegistry::new()),
            Arc::new(TemplateEngine::new(states)),
            events,
        );
        let mut context = ExecutionContext::new();
        context.set_var("gate", json!(case.gate));
        let result = executor
            .execute(
                &[
                    case.action,
                    json!({"event": EVENT, "event_data": {"mark": "after"}}),
                ],
                &mut context,
            )
            .await;

        let mut delivered = Vec::new();
        loop {
            match receiver.try_recv() {
                Ok(event) => delivered.push(event.data["mark"].as_str().unwrap().to_owned()),
                Err(TryRecvError::Empty) => break,
                Err(error) => panic!("lost observations for {}: {error}", case.name),
            }
        }
        let matches = match &case.events {
            Some(expected) => result.is_ok() && &delivered == expected,
            None => {
                matches!(result, Err(ScriptExecutorError::InvalidAction(_))) && delivered.is_empty()
            }
        };
        if !matches {
            mismatches.push(format!(
                "{}: expected {:?}, got {result:?}, events {delivered:?}",
                case.name, case.events,
            ));
        }
    }
    assert!(observed_cases > 0, "no fixtures for {group}");
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[tokio::test]
async fn disabled_branches_reject_malformed_bodies_without_effects() {
    check("disabled_bodies").await;
}

#[tokio::test]
async fn untaken_bodies_are_checked_before_the_matching_branch_fires() {
    check("untaken_bodies").await;
}

#[tokio::test]
async fn nested_bodies_are_checked_before_any_branch_step_runs() {
    check("nested_bodies").await;
}

#[tokio::test]
async fn branch_bodies_accept_single_actions_and_empty_sequences() {
    check("body_forms").await;
}

#[tokio::test]
async fn both_branch_kinds_apply_stock_literal_enabled_rules_before_evaluation() {
    check("literal_enabled").await;
}

#[tokio::test]
async fn both_branch_kinds_use_run_variables_and_template_truth_for_enabled() {
    check("template_enabled").await;
}

#[tokio::test]
async fn invalid_enabled_values_never_run_a_branch_or_the_following_action() {
    check("invalid_enabled").await;
}
