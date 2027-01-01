use ha_core::SupportsResponse;
use ha_event_bus::EventBus;
use ha_script::{ExecutionContext, ScriptExecutor, ScriptExecutorError, ScriptExecutorResult};
use ha_service_registry::ServiceRegistry;
use ha_state_store::StateStore;
use ha_template::TemplateEngine;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type ServiceName = (&'static str, &'static str);

const NAMES: [ServiceName; 3] = [
    ("service", "scene.turn_on"),
    ("action", "scene.reload"),
    ("service_template", "scene.apply"),
];

#[derive(Debug)]
struct Observation {
    result: ScriptExecutorResult<Option<Value>>,
    dispatched: Vec<&'static str>,
    after: Option<Value>,
}

async fn run(action: Value) -> Observation {
    let events = Arc::new(EventBus::new());
    let states = Arc::new(StateStore::new(events.clone()));
    let registry = Arc::new(ServiceRegistry::new());
    let dispatched = Arc::new(Mutex::new(Vec::new()));
    for (_, full_name) in NAMES {
        let (domain, service) = full_name.split_once('.').unwrap();
        let dispatched = dispatched.clone();
        registry.register(
            domain,
            service,
            move |_| {
                let dispatched = dispatched.clone();
                async move {
                    dispatched.lock().unwrap().push(full_name);
                    Ok(None)
                }
            },
            None,
            SupportsResponse::None,
        );
    }
    let executor = ScriptExecutor::new(
        states.clone(),
        registry,
        Arc::new(TemplateEngine::new(states)),
        events,
    );
    let mut ctx = ExecutionContext::new();
    let result = executor
        .execute(&[action, json!({"variables": {"after": true}})], &mut ctx)
        .await;
    let dispatched = dispatched.lock().unwrap().clone();
    Observation {
        result,
        dispatched,
        after: ctx.get_var("after").cloned(),
    }
}

fn service_names(names: impl IntoIterator<Item = ServiceName>) -> Value {
    Value::Object(
        names
            .into_iter()
            .map(|(key, name)| (key.to_owned(), json!(name)))
            .collect(),
    )
}

#[tokio::test]
async fn competing_service_names_are_rejected_before_dispatch_or_the_next_step() {
    let [service, action, template] = NAMES;
    let rename_conflict = "Cannot specify both 'service' and 'action'";
    let template_conflict = "same group of exclusion 'service name'";
    let conflicts: &[(&[ServiceName], &str)] = &[
        (&[service, action], rename_conflict),
        (&[service, template], template_conflict),
        (&[action, template], template_conflict),
        (&[service, action, template], rename_conflict),
        (&[action, template, service], rename_conflict),
        (&[template, service, action], rename_conflict),
    ];
    let mut mismatches = Vec::new();
    for &(fields, expected) in conflicts {
        for order in [fields.to_vec(), fields.iter().rev().copied().collect()] {
            let seen = run(service_names(order.iter().copied())).await;
            // A "missing field `service`" error does not demonstrate exclusivity.
            if !matches!(&seen.result, Err(ScriptExecutorError::InvalidAction(message)) if message.contains(expected))
                || !seen.dispatched.is_empty()
                || seen.after.is_some()
            {
                mismatches.push(format!("{order:?}: expected {expected:?}, got {seen:?}"));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[tokio::test]
async fn each_single_service_name_dispatches_once_and_allows_the_next_step() {
    let mut mismatches = Vec::new();
    for (key, name) in NAMES {
        let seen = run(service_names([(key, name)])).await;
        if !matches!(seen.result, Ok(None))
            || seen.dispatched != [name]
            || seen.after != Some(json!(true))
        {
            mismatches.push(format!("{key}: expected one call to {name}, got {seen:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[tokio::test]
async fn service_data_and_target_options_can_coexist_with_a_single_name() {
    for action in [
        json!({
            "service": "scene.turn_on",
            "data": {"transition": 1},
            "data_template": {"marker": "editor"},
        }),
        json!({
            "service": "scene.turn_on",
            "entity_id": "scene.legacy",
            "target": {"entity_id": "scene.reading"},
        }),
    ] {
        let seen = run(action.clone()).await;
        assert!(
            matches!(seen.result, Ok(None))
                && seen.dispatched == ["scene.turn_on"]
                && seen.after == Some(json!(true)),
            "{action}: expected one dispatch and the next step, got {seen:?}",
        );
    }
}
