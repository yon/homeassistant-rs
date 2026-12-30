use super::AutomationEngine;
use crate::load_automations;
use ha_automation::{ConditionError, EvalContext, TriggerError, TriggerEvalContext};
use ha_core::events::STATE_CHANGED;
use ha_core::{Context, EntityId, Event};
use ha_event_bus::EventBus;
use ha_script::executor::{ExecutionContext, ScriptExecutor, ScriptExecutorError};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use std::fs;
use std::future::Future;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::broadcast::error::TryRecvError;
use tracing::instrument::WithSubscriber;
use tracing::Level;
use tracing_subscriber::FmtSubscriber;

const AUTOMATION_ID: &str = "runtime_privacy_probe";
const FOLLOWING_EVENT: &str = "runtime_privacy_action_reached";
const PRIVATE_ENTITY: &str = "SYNTHETIC_PRIVATE_CONDITION_ENTITY";

fn fixture(entity: &str) -> TempDir {
    // A synthetic state condition uses the same YAML substitution as server startup.
    automation_fixture(
        "",
        "    - condition: state\n      entity_id: !secret condition_entity\n      state: \"on\"\n",
        &format!("condition_entity: {entity}\n"),
    )
}

fn automation_fixture(config: &str, actions: &str, secrets: &str) -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("configuration.yaml"),
        format!(
            "automation:\n  id: {AUTOMATION_ID}\n{config}  action:\n{actions}    - event: {FOLLOWING_EVENT}\n"
        ),
    )
    .unwrap();
    fs::write(dir.path().join("secrets.yaml"), secrets).unwrap();
    dir
}

fn engine() -> AutomationEngine {
    let events = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(events.clone()));
    let templates = Arc::new(TemplateEngine::new(states.clone()));
    AutomationEngine::new(events, states, Arc::new(ServiceRegistry::new()), templates)
}

async fn load_rule(engine: &AutomationEngine, dir: &TempDir) {
    let configs = load_automations(dir.path());
    assert_eq!(configs.len(), 1, "the rule must reach the runtime engine");
    engine.manager().write().await.load(configs).unwrap();
}

async fn runtime_logs(dir: &TempDir, level: Level, run: impl Future<Output = ()>) -> String {
    let log_path = dir.path().join("runtime.log");
    // The same level applies to the server, trigger evaluator, and script executor.
    let subscriber = FmtSubscriber::builder()
        .with_max_level(level)
        .with_ansi(false)
        .without_time()
        .with_target(false)
        .with_writer(fs::File::create(&log_path).unwrap())
        .finish();
    run.with_subscriber(subscriber).await;
    fs::read_to_string(log_path).unwrap()
}

async fn trigger_with_logs(engine: &AutomationEngine, dir: &TempDir, level: Level) -> String {
    load_rule(engine, dir).await;
    runtime_logs(dir, level, engine.trigger(AUTOMATION_ID, None)).await
}

fn errors(logs: &str) -> impl Iterator<Item = &str> {
    logs.lines()
        .filter_map(|line| line.trim_start().strip_prefix("ERROR "))
}

fn assert_private<const N: usize>(logs: &str, fields: [(&str, &str); N]) {
    let leaked: Vec<_> = fields
        .into_iter()
        .filter_map(|(label, value)| logs.contains(value).then_some(label))
        .collect();
    assert!(leaked.is_empty(), "logs exposed: {leaked:?}");
}

#[tokio::test]
async fn invalid_script_condition_logs_a_category_without_the_resolved_secret_at_trace() {
    let engine = engine();
    let dir = fixture(PRIVATE_ENTITY);
    let mut events = engine.event_bus.subscribe(FOLLOWING_EVENT);
    let logs = trigger_with_logs(&engine, &dir, Level::TRACE).await;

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
    let logs = trigger_with_logs(&engine, &dir, Level::TRACE).await;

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

fn device_fixture() -> TempDir {
    automation_fixture(
        "  condition:\n    - condition: device\n      device_id: fixture-device\n      domain: !secret device_domain\n",
        "",
        "device_domain: SYNTHETIC_PRIVATE_DEVICE_DOMAIN\n",
    )
}

#[tokio::test]
async fn unsupported_device_guard_logs_its_category_without_the_resolved_domain_at_info() {
    let engine = engine();
    let dir = device_fixture();
    let mut events = engine.event_bus.subscribe(FOLLOWING_EVENT);
    let logs = trigger_with_logs(&engine, &dir, Level::INFO).await;

    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let diagnostics: Vec<_> = errors(&logs).collect();
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one error for the unsupported device guard");
    };
    assert!(diagnostic.contains(AUTOMATION_ID));
    let category = diagnostic.to_ascii_lowercase();
    assert!(category.contains("condition") && category.contains("device"));
    assert!(
        !logs.contains("SYNTHETIC_PRIVATE_DEVICE_DOMAIN"),
        "condition error logged the resolved domain"
    );
}

#[test]
fn unsupported_device_guard_returns_the_resolved_domain_to_its_caller() {
    let engine = engine();
    let configs = load_automations(device_fixture().path());
    let result = engine
        .condition_evaluator
        .evaluate_all(&configs[0].conditions, &EvalContext::new());
    assert!(matches!(
        result,
        Err(ConditionError::UnsupportedDevice(domain))
            if domain == "SYNTHETIC_PRIVATE_DEVICE_DOMAIN"
    ));
}

#[tokio::test]
async fn nonmatching_state_guard_does_not_log_its_comparison_inputs_at_trace() {
    let engine = engine();
    let dir = automation_fixture(
        "  condition:\n    - condition: state\n      entity_id: sensor.privacy_input\n      state: !secret expected_state\n",
        "",
        "expected_state: SYNTHETIC_PRIVATE_EXPECTED_STATE\n",
    );
    set_state(
        &engine,
        "sensor.privacy_input",
        "SYNTHETIC_PRIVATE_CURRENT_STATE",
    );
    let mut events = engine.event_bus.subscribe(FOLLOWING_EVENT);
    let logs = trigger_with_logs(&engine, &dir, Level::TRACE).await;

    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert!(errors(&logs).next().is_none(), "a nonmatch is not an error");
    assert!(logs.contains(AUTOMATION_ID) && logs.contains("Conditions not met"));
    assert_private(
        &logs,
        [
            ("expected state", "SYNTHETIC_PRIVATE_EXPECTED_STATE"),
            ("current state", "SYNTHETIC_PRIVATE_CURRENT_STATE"),
        ],
    );
}

#[tokio::test]
async fn failed_stop_logs_a_category_without_its_reason_at_debug() {
    let engine = engine();
    let dir = automation_fixture(
        "",
        "    - stop: !secret stop_reason\n      error: true\n",
        "stop_reason: SYNTHETIC_PRIVATE_STOP_REASON\n",
    );
    let mut events = engine.event_bus.subscribe(FOLLOWING_EVENT);
    // DEBUG isolates the stop's own logging from the full action dump at TRACE.
    let logs = trigger_with_logs(&engine, &dir, Level::DEBUG).await;

    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    let diagnostics: Vec<_> = errors(&logs).collect();
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one failure for the error stop");
    };
    assert!(diagnostic.contains(AUTOMATION_ID) && diagnostic.contains("Script stopped"));
    assert!(
        !logs.contains("SYNTHETIC_PRIVATE_STOP_REASON"),
        "stop logged its reason"
    );
}

fn set_state(engine: &AutomationEngine, entity: &str, value: &str) {
    engine.state_machine.set(
        entity.parse().unwrap(),
        value,
        Default::default(),
        Context::new(),
    );
}

fn state_event(engine: &AutomationEngine, value: &str) -> Arc<Event> {
    let mut changes = engine.event_bus.subscribe(STATE_CHANGED);
    set_state(engine, "sensor.privacy_input", value);
    changes
        .try_recv()
        .expect("native state store must emit the event")
}

async fn process_one_event(engine: &AutomationEngine, event: &Event) {
    AutomationEngine::process_event(
        event,
        &engine.event_bus,
        &engine.state_machine,
        &engine.service_registry,
        &engine.template_engine,
        &engine.manager,
        &engine.trigger_evaluator,
        &engine.condition_evaluator,
        &engine.executing,
    )
    .await;
    // A matched rule would schedule the immediate marker action on this test runtime.
    tokio::task::yield_now().await;
}

#[tokio::test]
async fn trigger_error_logs_a_category_without_the_threshold_reading_at_info() {
    let engine = engine();
    let dir = automation_fixture(
        "  trigger:\n    - platform: numeric_state\n      entity_id: sensor.privacy_input\n      above: sensor.privacy_limit\n",
        "",
        "",
    );
    set_state(
        &engine,
        "sensor.privacy_limit",
        "SYNTHETIC_PRIVATE_TRIGGER_READING",
    );
    let event = state_event(&engine, "20");
    let mut effects = engine.event_bus.subscribe(FOLLOWING_EVENT);
    load_rule(&engine, &dir).await;
    let logs = runtime_logs(&dir, Level::INFO, process_one_event(&engine, &event)).await;

    assert!(matches!(effects.try_recv(), Err(TryRecvError::Empty)));
    let warnings: Vec<_> = logs
        .lines()
        .filter(|line| line.trim_start().starts_with("WARN "))
        .collect();
    let [diagnostic] = warnings.as_slice() else {
        panic!("expected one trigger failure");
    };
    assert!(diagnostic.contains(AUTOMATION_ID));
    assert!(diagnostic.to_ascii_lowercase().contains("invalid trigger"));

    let configs = load_automations(dir.path());
    let result = engine.trigger_evaluator.evaluate(
        &configs[0].triggers[0],
        &event,
        &TriggerEvalContext::new(),
    );
    assert!(matches!(
        result,
        Err(TriggerError::InvalidConfig(detail))
            if detail.contains("SYNTHETIC_PRIVATE_TRIGGER_READING")
                && detail.contains("not a number")
    ));
    assert!(
        !logs.contains("SYNTHETIC_PRIVATE_TRIGGER_READING"),
        "trigger warning logged the threshold reading"
    );
}

#[tokio::test]
async fn nonmatching_trigger_does_not_log_its_filter_or_state_values_at_trace() {
    let engine = engine();
    let dir = automation_fixture(
        "  trigger:\n    - platform: state\n      entity_id: sensor.privacy_input\n      to: !secret trigger_filter\n",
        "",
        "trigger_filter: SYNTHETIC_PRIVATE_TRIGGER_FILTER\n",
    );
    set_state(
        &engine,
        "sensor.privacy_input",
        "SYNTHETIC_PRIVATE_OLD_STATE",
    );
    let event = state_event(&engine, "SYNTHETIC_PRIVATE_NEW_STATE");
    let mut effects = engine.event_bus.subscribe(FOLLOWING_EVENT);
    load_rule(&engine, &dir).await;
    let logs = runtime_logs(&dir, Level::TRACE, process_one_event(&engine, &event)).await;

    assert!(matches!(effects.try_recv(), Err(TryRecvError::Empty)));
    let configs = load_automations(dir.path());
    assert!(matches!(
        engine.trigger_evaluator.evaluate(
            &configs[0].triggers[0],
            &event,
            &TriggerEvalContext::new(),
        ),
        Ok(None)
    ));
    assert!(logs.contains("TRACE") && logs.contains("Processing event"));
    assert_private(
        &logs,
        [
            ("trigger filter", "SYNTHETIC_PRIVATE_TRIGGER_FILTER"),
            ("old state", "SYNTHETIC_PRIVATE_OLD_STATE"),
            ("new state", "SYNTHETIC_PRIVATE_NEW_STATE"),
        ],
    );
}

#[tokio::test]
async fn failed_template_trigger_does_not_log_its_source_at_trace() {
    let engine = engine();
    let dir = automation_fixture(
        "  trigger:\n    - platform: template\n      value_template: !secret trigger_template\n",
        "",
        "trigger_template: \"{{ SYNTHETIC_PRIVATE_TEMPLATE_FUNCTION() }}\"\n",
    );
    let event = state_event(&engine, "on");
    let mut effects = engine.event_bus.subscribe(FOLLOWING_EVENT);
    load_rule(&engine, &dir).await;
    let logs = runtime_logs(&dir, Level::TRACE, process_one_event(&engine, &event)).await;

    assert!(matches!(effects.try_recv(), Err(TryRecvError::Empty)));
    let diagnostic = logs
        .lines()
        .find(|line| line.trim_start().starts_with("WARN "))
        .expect("expected a warning for the failed template trigger");
    assert!(diagnostic.contains(AUTOMATION_ID));
    assert!(diagnostic.to_ascii_lowercase().contains("template"));
    assert!(
        !logs.contains("SYNTHETIC_PRIVATE_TEMPLATE_FUNCTION"),
        "trigger logging exposed the resolved template source"
    );
}
