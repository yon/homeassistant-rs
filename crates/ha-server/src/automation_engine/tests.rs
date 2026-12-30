use super::AutomationEngine;
use crate::load_automations;
use ha_core::{Context, EntityId};
use ha_event_bus::EventBus;
use ha_script::executor::{ExecutionContext, ScriptExecutor, ScriptExecutorError};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use std::fs;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::broadcast::error::TryRecvError;
use tracing::instrument::WithSubscriber;
use tracing::Level;
use tracing_subscriber::{filter::Targets, layer::SubscriberExt, Layer};

const AUTOMATION_ID: &str = "runtime_privacy_probe";
const FOLLOWING_EVENT: &str = "runtime_privacy_action_reached";
const PRIVATE_ENTITY: &str = "SYNTHETIC_PRIVATE_CONDITION_ENTITY";

fn fixture(entity: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    // A synthetic state condition uses the same YAML substitution as server startup.
    fs::write(
        dir.path().join("configuration.yaml"),
        format!(
            r#"automation:
  id: {AUTOMATION_ID}
  action:
    - condition: state
      entity_id: !secret condition_entity
      state: "on"
    - event: {FOLLOWING_EVENT}
"#
        ),
    )
    .unwrap();
    fs::write(
        dir.path().join("secrets.yaml"),
        format!("condition_entity: {entity}\n"),
    )
    .unwrap();
    dir
}

fn engine() -> AutomationEngine {
    let events = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(events.clone()));
    let templates = Arc::new(TemplateEngine::new(states.clone()));
    AutomationEngine::new(events, states, Arc::new(ServiceRegistry::new()), templates)
}

async fn trigger_with_logs(engine: &AutomationEngine, dir: &TempDir) -> String {
    let configs = load_automations(dir.path());
    assert_eq!(configs.len(), 1, "the rule must reach the runtime engine");
    engine.manager().write().await.load(configs).unwrap();

    let log_path = dir.path().join("runtime.log");
    let targets = Targets::new().with_default(Level::INFO).with_target(
        concat!(env!("CARGO_CRATE_NAME"), "::automation_engine"),
        Level::TRACE,
    );
    let subscriber = tracing_subscriber::registry().with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .without_time()
            .with_target(false)
            .with_writer(fs::File::create(&log_path).unwrap())
            .with_filter(targets),
    );
    engine
        .trigger(AUTOMATION_ID, None)
        .with_subscriber(subscriber)
        .await;
    fs::read_to_string(log_path).unwrap()
}

fn errors(logs: &str) -> impl Iterator<Item = &str> {
    logs.lines()
        .filter_map(|line| line.trim_start().strip_prefix("ERROR "))
}

#[tokio::test]
async fn invalid_script_condition_logs_a_category_without_the_resolved_secret() {
    let engine = engine();
    let dir = fixture(PRIVATE_ENTITY);
    let mut events = engine.event_bus.subscribe(FOLLOWING_EVENT);
    let logs = trigger_with_logs(&engine, &dir).await;

    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let diagnostics: Vec<_> = errors(&logs).collect();
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one automation runtime error");
    };
    assert!(diagnostic.contains(AUTOMATION_ID), "locate the failed rule");
    assert!(
        diagnostic.to_ascii_lowercase().contains("invalid action"),
        "identify the invalid action without printing its input"
    );
    assert!(
        !logs.contains(PRIVATE_ENTITY),
        "runtime logs exposed the resolved synthetic secret"
    );
}

#[tokio::test]
async fn valid_script_condition_runs_the_following_action_without_error() {
    let engine = engine();
    let dir = fixture("light.runtime_privacy_control");
    engine.state_machine.set(
        EntityId::new("light", "runtime_privacy_control").unwrap(),
        "on",
        Default::default(),
        Context::new(),
    );
    let mut events = engine.event_bus.subscribe(FOLLOWING_EVENT);
    let logs = trigger_with_logs(&engine, &dir).await;

    assert!(events.try_recv().is_ok(), "the following event must fire");
    assert!(errors(&logs).next().is_none());
    assert!(logs.contains("Automation completed successfully"));
}

#[tokio::test]
async fn invalid_script_condition_keeps_the_detailed_error_for_its_caller() {
    let engine = engine();
    let dir = fixture(PRIVATE_ENTITY);
    let configs = load_automations(dir.path());
    let executor = ScriptExecutor::new(
        engine.state_machine.clone(),
        engine.service_registry.clone(),
        engine.template_engine.clone(),
        engine.event_bus.clone(),
    );

    let Err(ScriptExecutorError::InvalidAction(detail)) = executor
        .execute(&configs[0].actions, &mut ExecutionContext::new())
        .await
    else {
        panic!("the script caller must receive a validation error");
    };
    assert!(detail.contains(r#"Key("entity_id")"#));
    assert!(detail.contains(&format!(
        "Entity {PRIVATE_ENTITY} is neither a valid entity ID nor a valid UUID"
    )));
}
