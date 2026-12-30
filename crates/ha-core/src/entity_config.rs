//! Typed inputs for Home Assistant's entity configuration validators.

use crate::EntityId;
use serde::Serialize;
use serde_json::Value;
use thiserror::Error;

/// Opaque registry identifier validated by [`entity_id_or_uuid`].
///
/// ```compile_fail
/// use ha_core::entity_config::RegistryEntryId;
/// let _ = RegistryEntryId("unchecked".into());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct RegistryEntryId(String);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum EntityReference {
    Entity(EntityId),
    Registry(RegistryEntryId),
}

impl From<EntityReference> for String {
    fn from(reference: EntityReference) -> Self {
        match reference {
            EntityReference::Entity(id) => id.to_string(),
            EntityReference::Registry(id) => id.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InputError {
    #[error("Entity IDs cannot be None")]
    NullList,
    #[error("Entity IDs must be a string or a list")]
    NotIterable,
    #[error("Entity {0} is neither a valid entity ID nor a valid UUID")]
    InvalidReference(String),
}

/// Validate one reference without CSV trimming, case-folding a registry ID or
/// resolving it against a running registry.
pub fn entity_id_or_uuid(value: &Value) -> Result<EntityReference, InputError> {
    let text = input_text(value);
    if matches!(value, Value::String(_) | Value::Bool(_) | Value::Number(_)) {
        let lower = text.to_lowercase();
        // Stock applies the double-underscore restriction to the entire ID.
        if !lower.contains("__") {
            if let Ok(id) = lower.parse::<EntityId>() {
                return Ok(EntityReference::Entity(id));
            }
        }
    }
    if let Some(text) = value.as_str().filter(|text| {
        text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }) {
        return Ok(EntityReference::Registry(RegistryEntryId(text.to_owned())));
    }
    Err(InputError::InvalidReference(text.into_owned()))
}

/// Validate a list of references, reporting the first failure at the list owner.
pub fn entity_ids_or_uuids(value: &Value) -> Result<Vec<EntityReference>, InputError> {
    match value {
        Value::Array(values) => values.iter().map(entity_id_or_uuid).collect(),
        Value::Object(mapping) => mapping
            .keys()
            .map(|key| entity_id_or_uuid(&Value::String(key.clone())))
            .collect(),
        Value::String(csv) => csv
            .split(',')
            .map(|id| entity_id_or_uuid(&Value::String(id.trim().into())))
            .collect(),
        Value::Null => Err(InputError::NullList),
        _ => Err(InputError::NotIterable),
    }
}

fn input_text(value: &Value) -> std::borrow::Cow<'_, str> {
    match value {
        Value::String(text) => text.as_str().into(),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        _ => value.to_string().into(),
    }
}
