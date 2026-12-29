//! Dispatch registry-backed light commands without access to observed state.

use std::collections::HashSet;
use std::sync::Arc;

use ha_core::{EntityId, ServiceCall};
use ha_py_bridge::py_bridge::{call_python_entity_service_async, AsyncBridge};
use ha_service_registry::{ServiceDescription, ServiceError, ServiceRegistry, ServiceResult};
use serde_json::Value;
use tracing::{debug, warn};

#[derive(Clone, Copy)]
enum LightCommand {
    Toggle,
    TurnOff,
    TurnOn,
}

impl LightCommand {
    fn from_service(service: &str) -> Option<Self> {
        match service {
            "toggle" => Some(Self::Toggle),
            "turn_off" => Some(Self::TurnOff),
            "turn_on" => Some(Self::TurnOn),
            _ => None,
        }
    }

    fn service(self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::TurnOff => "turn_off",
            Self::TurnOn => "turn_on",
        }
    }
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
            if entity.domain() != "light" {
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
        for target in &self.targets {
            send(target, self.command, &self.options).map_err(|failure| {
                ServiceError::CallFailed(format!(
                    "light.{} for {target}: {}",
                    self.command.service(),
                    failure.message()
                ))
            })?;
        }
        Ok(None)
    }
}

enum DispatchFailure {
    Unavailable,
    Unconfirmed,
}

impl DispatchFailure {
    fn message(self) -> &'static str {
        match self {
            Self::Unavailable => "dispatcher unavailable",
            Self::Unconfirmed => "dispatch outcome unconfirmed",
        }
    }
}

/// The light handler receives dispatch access only. Observation stays with the
/// provider's existing path, including any optimistic state it owns.
pub(super) fn register(
    services: &ServiceRegistry,
    description: ServiceDescription,
    bridge: Option<Arc<AsyncBridge>>,
) {
    let Some(command) = LightCommand::from_service(&description.service) else {
        warn!(service = %description.service, "Unsupported registry-backed light command");
        return;
    };
    services.register_with_description(description, move |call: ServiceCall| {
        let bridge = bridge.clone();
        async move {
            CheckedLightRequest::new(command, call.service_data)?.dispatch(|entity, command, options| {
                let bridge = bridge.as_deref().ok_or(DispatchFailure::Unavailable)?;
                match call_python_entity_service_async(
                    bridge,
                    &entity.to_string(),
                    command.service(),
                    options.clone(),
                ) {
                    Ok(true) => Ok(()),
                    // The legacy adapter can return false after a command was sent.
                    // Treat it as uncertain and do not fall back or retry.
                    Ok(false) => Err(DispatchFailure::Unconfirmed),
                    Err(error) => {
                        debug!(%entity, service = command.service(), %error, "Light dispatch did not confirm an outcome");
                        Err(DispatchFailure::Unconfirmed)
                    }
                }
            })
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
            json!({"entity_id": ["light.hall", "light.desk"]}),
        )
        .unwrap();
        let mut sent = Vec::new();

        let result = request.dispatch(|target, command, _| {
            sent.push(target.to_string());
            assert_eq!(command.service(), "toggle");
            Err(DispatchFailure::Unconfirmed)
        });

        assert_eq!(sent, ["light.hall"]);
        assert!(matches!(result, Err(ServiceError::CallFailed(message))
            if message == "light.toggle for light.hall: dispatch outcome unconfirmed"));
    }
}
