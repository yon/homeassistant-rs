//! Dispatch registry-backed light commands without access to observed state.

use std::collections::HashSet;
use std::sync::Arc;

use ha_core::{EntityId, ServiceCall};
#[cfg(feature = "python")]
use ha_py_bridge::py_bridge::{call_python_entity_service_async, AsyncBridge};
#[cfg(feature = "python")]
use ha_service_registry::{ServiceDescription, ServiceRegistry};
use ha_service_registry::{ServiceError, ServiceResult};
use serde_json::Value;
#[cfg(feature = "python")]
use tracing::{debug, warn};

#[derive(Clone, Copy)]
pub(super) enum LightCommand {
    Toggle,
    TurnOff,
    TurnOn,
}

impl LightCommand {
    pub(super) const ALL: [Self; 3] = [Self::TurnOn, Self::TurnOff, Self::Toggle];

    #[cfg(feature = "python")]
    fn from_service(service: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|command| command.service() == service)
    }

    pub(super) fn service(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::TurnOff => "turn_off",
            Self::TurnOn => "turn_on",
        }
    }

    fn execute(
        self,
        call: ServiceCall,
        send: impl FnMut(&EntityId, LightCommand, &Value) -> Result<(), DispatchFailure>,
    ) -> ServiceResult {
        CheckedLightRequest::new(self, call.service_data)?.dispatch(send)
    }
}

fn is_light_domain(domain: &str) -> bool {
    domain == "light"
}

pub(super) fn includes_light_target(target: &Value) -> bool {
    fn names_light(value: &Value) -> bool {
        value
            .as_str()
            .and_then(|id| id.split_once('.'))
            .is_some_and(|(domain, _)| is_light_domain(domain))
    }
    names_light(target)
        || target
            .as_array()
            .is_some_and(|ids| ids.iter().any(names_light))
}

struct CheckedLightRequest {
    command: LightCommand,
    targets: Vec<EntityId>,
    options: Value,
}

impl CheckedLightRequest {
    fn new(command: LightCommand, mut options: Value) -> Result<Self, ServiceError> {
        fn invalid_targets() -> ServiceError {
            ServiceError::InvalidData("expected one or more light entity IDs".into())
        }

        let target = options
            .as_object_mut()
            .and_then(|data| data.remove("entity_id"))
            .ok_or_else(invalid_targets)?;
        let ids = match &target {
            Value::String(_) => std::slice::from_ref(&target),
            Value::Array(ids) if !ids.is_empty() => ids,
            _ => return Err(invalid_targets()),
        };
        let mut seen = HashSet::new();
        let mut targets = Vec::with_capacity(ids.len());
        for id in ids {
            let id = id.as_str().ok_or_else(invalid_targets)?;
            let entity = id.parse::<EntityId>().map_err(|_| invalid_targets())?;
            if !is_light_domain(entity.domain()) {
                return Err(invalid_targets());
            }
            if seen.insert(id) {
                targets.push(entity);
            }
        }
        Ok(Self {
            command,
            targets,
            options,
        })
    }

    fn dispatch(
        self,
        mut send: impl FnMut(&EntityId, LightCommand, &Value) -> Result<(), DispatchFailure>,
    ) -> ServiceResult {
        let mut failures = Vec::new();
        for target in &self.targets {
            if let Err(failure) = send(target, self.command, &self.options) {
                failures.push((target, failure));
            }
        }
        let service = self.command.service();
        match failures.as_slice() {
            [] => Ok(None),
            [(target, failure)] if self.targets.len() == 1 => Err(ServiceError::CallFailed(
                format!("light.{service} for {target}: {}", failure.message()),
            )),
            _ => {
                let total = self.targets.len();
                let confirmed = total - failures.len();
                let details = failures
                    .iter()
                    .map(|(target, failure)| format!("{target}: {}", failure.message()))
                    .collect::<Vec<_>>()
                    .join("; ");
                Err(ServiceError::CallFailed(format!(
                    "light.{service} dispatch incomplete ({confirmed} of {total} confirmed): {details}"
                )))
            }
        }
    }
}

enum DispatchFailure {
    Unavailable,
    #[cfg(feature = "python")]
    Unconfirmed,
}

impl DispatchFailure {
    fn message(&self) -> &'static str {
        match self {
            Self::Unavailable => "dispatcher unavailable",
            #[cfg(feature = "python")]
            Self::Unconfirmed => "dispatch outcome unconfirmed",
        }
    }
}

type SendLightCommand =
    dyn Fn(&EntityId, LightCommand, &Value) -> Result<(), DispatchFailure> + Send + Sync;

#[derive(Clone, Default)]
pub(super) struct LightDispatcher(Option<Arc<SendLightCommand>>);

impl LightDispatcher {
    #[cfg(feature = "python")]
    pub(super) fn from_python(bridge: Option<Arc<AsyncBridge>>) -> Self {
        Self(bridge.map(|bridge| -> Arc<SendLightCommand> {
            Arc::new(move |entity, command, options| {
                match call_python_entity_service_async(
                    &bridge,
                    &entity.to_string(),
                    command.service(),
                    options.clone(),
                ) {
                    Ok(true) => Ok(()),
                    // The bridge may fail after sending. Never fall back or retry.
                    Ok(false) => Err(DispatchFailure::Unconfirmed),
                    Err(error) => {
                        debug!(%entity, service = command.service(), %error, "Light dispatch did not confirm an outcome");
                        Err(DispatchFailure::Unconfirmed)
                    }
                }
            })
        }))
    }

    pub(super) fn execute(&self, command: LightCommand, call: ServiceCall) -> ServiceResult {
        command.execute(call, |entity, command, options| {
            self.send(entity, command, options)
        })
    }

    fn send(
        &self,
        entity: &EntityId,
        command: LightCommand,
        options: &Value,
    ) -> Result<(), DispatchFailure> {
        self.0.as_ref().ok_or(DispatchFailure::Unavailable)?(entity, command, options)
    }
}

/// The light handler receives dispatch access only. Observation stays with the
/// provider's existing path, including any optimistic state it owns.
#[cfg(feature = "python")]
pub(super) fn register(
    services: &ServiceRegistry,
    description: ServiceDescription,
    bridge: Option<Arc<AsyncBridge>>,
) {
    let dispatcher = LightDispatcher::from_python(bridge);
    register_with_dispatch(services, description, move |entity, command, options| {
        dispatcher.send(entity, command, options)
    });
}

#[cfg(feature = "python")]
fn register_with_dispatch(
    services: &ServiceRegistry,
    description: ServiceDescription,
    send: impl Fn(&EntityId, LightCommand, &Value) -> Result<(), DispatchFailure>
        + Clone
        + Send
        + Sync
        + 'static,
) {
    let Some(command) = LightCommand::from_service(&description.service) else {
        warn!(service = %description.service, "Unsupported registry-backed light command");
        return;
    };
    services.register_with_description(description, move |call: ServiceCall| {
        let send = send.clone();
        async move { command.execute(call, send) }
    });
}

#[cfg(all(test, feature = "python"))]
mod tests {
    use super::*;
    use crate::tests::{create_test_hass, light_api_request, with_light_test_api};
    use ha_core::{Context, SupportsResponse, STATE_OFF};
    use serde_json::json;
    use std::sync::Mutex;
    use tempfile::TempDir;

    #[tokio::test]
    async fn public_light_batch_attempts_every_distinct_target_without_writing_state() {
        let temp = TempDir::new().unwrap();
        let hass = create_test_hass(&temp);
        let sent = Arc::new(Mutex::new(Vec::new()));
        let dispatcher_calls = sent.clone();
        register_with_dispatch(
            &hass.services,
            ServiceDescription {
                domain: "light".into(),
                service: "turn_on".into(),
                name: None,
                description: None,
                schema: None,
                target: None,
                supports_response: SupportsResponse::None,
            },
            move |entity, command, options| {
                dispatcher_calls.lock().unwrap().push((
                    entity.to_string(),
                    command.service(),
                    options["brightness"].as_u64().unwrap(),
                ));
                if entity.object_id() == "reject" {
                    return Err(DispatchFailure::Unconfirmed);
                }
                Ok(())
            },
        );

        let paths =
            ["light.good", "light.reject", "light.after"].map(|id| format!("/api/states/{id}"));
        for id in ["light.good", "light.reject", "light.after"] {
            hass.states.set(
                id.parse().unwrap(),
                STATE_OFF,
                Default::default(),
                Context::new(),
            );
        }
        with_light_test_api(&hass, temp.path(), async |addr| {
            let mut before = Vec::new();
            for path in &paths {
                let (status, snapshot) = light_api_request(addr, "GET", path, "").await;
                assert_eq!(status, 200);
                assert_eq!(snapshot["state"], STATE_OFF);
                before.push(snapshot);
            }
            let (status, reply) = light_api_request(
                addr,
                "POST",
                "/api/services/light/turn_on",
                r#"{"entity_id":["light.good","light.reject","light.after","light.reject"],"brightness":42}"#,
            )
            .await;

            {
                let sent = sent.lock().unwrap();
                assert_eq!(
                    sent.iter().map(|(id, command, value)| (id.as_str(), *command, *value)).collect::<Vec<_>>(),
                    [
                        ("light.good", "turn_on", 42),
                        ("light.reject", "turn_on", 42),
                        ("light.after", "turn_on", 42),
                    ]
                );
            }
            assert_eq!(status, 400);
            assert_eq!(
                reply["message"],
                "Service call failed: service call failed: light.turn_on dispatch incomplete (2 of 3 confirmed): light.reject: dispatch outcome unconfirmed"
            );
            for (path, snapshot) in paths.iter().zip(before) {
                assert_eq!(
                    light_api_request(addr, "GET", path, "").await,
                    (200, snapshot)
                );
            }
        })
        .await;
    }

    #[test]
    fn rejects_the_entire_request_if_any_target_is_invalid() {
        for ids in [
            json!(null),
            json!([]),
            json!(["light.hall", 3]),
            json!(["light.hall", "light.bad id"]),
            json!(["light.hall", "switch.hall"]),
        ] {
            assert!(matches!(
                CheckedLightRequest::new(LightCommand::TurnOn, json!({"entity_id": ids})),
                Err(ServiceError::InvalidData(_))
            ));
        }
    }

    #[test]
    fn sends_the_checked_command_and_original_options_once_per_distinct_target() {
        let request = CheckedLightRequest::new(
            LightCommand::TurnOn,
            json!({"entity_id": ["light.hall", "light.hall", "light.desk"], "brightness": 42}),
        )
        .unwrap();
        let mut sent = Vec::new();

        request
            .dispatch(|target, command, options| {
                sent.push(target.to_string());
                assert_eq!(command.service(), "turn_on");
                assert_eq!(*options, json!({"brightness": 42}));
                Ok(())
            })
            .unwrap();

        assert_eq!(sent, ["light.hall", "light.desk"]);
    }

    #[test]
    fn does_not_replay_an_unconfirmed_toggle() {
        let request = CheckedLightRequest::new(
            LightCommand::Toggle,
            json!({"entity_id": ["light.hall", "light.desk", "light.hall"]}),
        )
        .unwrap();
        let mut sent = Vec::new();

        let result = request.dispatch(|target, command, _| {
            sent.push(target.to_string());
            assert_eq!(command.service(), "toggle");
            if target.object_id() == "hall" {
                return Err(DispatchFailure::Unconfirmed);
            }
            Ok(())
        });

        assert_eq!(sent, ["light.hall", "light.desk"]);
        assert!(matches!(result, Err(ServiceError::CallFailed(message))
            if message == "light.toggle dispatch incomplete (1 of 2 confirmed): light.hall: dispatch outcome unconfirmed"));
    }
}
