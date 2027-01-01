//! Typed inputs for Home Assistant's entity configuration validators.

use crate::draft_input::{DraftInput, DraftKind};
use crate::template_validation::{
    decimal_digit, python_float_text, python_whitespace, write_python_quoted,
};
use serde::Serialize;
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

/// A checked draft reference, with no claim that it resolves at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct EntityReference(Reference);

impl EntityReference {
    /// Whether this is a named entity ID rather than a registry entry ID.
    pub fn is_entity_id(&self) -> bool {
        matches!(self.0, Reference::Entity(_))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum Reference {
    Entity(ConfigEntityName),
    Registry(RegistryEntryId),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
struct ConfigEntityName(String);

impl ConfigEntityName {
    fn parse(text: &str) -> Option<Self> {
        let name = text.to_lowercase();
        let (domain, object) = name.split_once('.')?;
        (is_config_id_segment(domain) && is_config_id_segment(object)).then_some(Self(name))
    }
}

/// Check the original domain or object ID of a configured entity without normalization.
/// Python decimal digits are allowed. Underscores must be single and interior.
pub fn is_config_id_segment(text: &str) -> bool {
    !text.is_empty()
        && !text.contains("__")
        && !text.starts_with('_')
        && !text.ends_with('_')
        && text
            .chars()
            .all(|ch| ch.is_ascii_lowercase() || ch == '_' || decimal_digit(ch).is_some())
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
pub fn entity_id_or_uuid(value: &DraftInput) -> Result<EntityReference, InputError> {
    match value.kind() {
        DraftKind::Number(number) => {
            let text = number_text(number);
            ConfigEntityName::parse(&text)
                .map(|name| EntityReference(Reference::Entity(name)))
                .ok_or(InputError::InvalidReference(text))
        }
        DraftKind::String(text) => parse_text(text),
        other => {
            let mut text = String::new();
            write_repr(other, &mut text);
            Err(InputError::InvalidReference(text))
        }
    }
}

fn parse_text(text: &str) -> Result<EntityReference, InputError> {
    if let Some(name) = ConfigEntityName::parse(text) {
        return Ok(EntityReference(Reference::Entity(name)));
    }
    // Stock's registry pattern ends at the string boundary or before one
    // final LF. It returns the original string in either case.
    let hex = text.strip_suffix('\n').unwrap_or(text);
    if hex.len() == 32 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Ok(EntityReference(Reference::Registry(RegistryEntryId(
            text.to_owned(),
        ))));
    }
    Err(InputError::InvalidReference(text.into()))
}

/// Validate a list of references, reporting the first failure at the list owner.
pub fn entity_ids_or_uuids(value: &DraftInput) -> Result<Vec<EntityReference>, InputError> {
    match value.kind() {
        DraftKind::Array(values) => values.iter().map(entity_id_or_uuid).collect(),
        DraftKind::Null => Err(InputError::NullList),
        DraftKind::Object(mapping) => mapping.keys().map(|key| parse_text(key)).collect(),
        DraftKind::String(csv) => csv
            .split(',')
            .map(|id| parse_text(id.trim_matches(python_whitespace)))
            .collect(),
        _ => Err(InputError::NotIterable),
    }
}

fn number_text(number: &serde_json::Number) -> String {
    match number.as_f64().filter(|_| number.is_f64()) {
        Some(value) => python_float_text(value),
        None => number.to_string(),
    }
}

fn write_repr(value: DraftKind<'_>, text: &mut String) {
    match value {
        DraftKind::Array(values) => {
            text.push('[');
            for (index, value) in values.iter().enumerate() {
                if index != 0 {
                    text.push_str(", ");
                }
                write_repr(value.kind(), text);
            }
            text.push(']');
        }
        DraftKind::Bool(value) => text.push_str(if value { "True" } else { "False" }),
        DraftKind::Null => text.push_str("None"),
        DraftKind::Number(value) => text.push_str(&number_text(value)),
        DraftKind::Object(mapping) => {
            text.push('{');
            for (index, (key, value)) in mapping.iter().enumerate() {
                if index != 0 {
                    text.push_str(", ");
                }
                write_python_quoted(key, text);
                text.push_str(": ");
                write_repr(value.kind(), text);
            }
            text.push('}');
        }
        DraftKind::String(value) => write_python_quoted(value, text),
    }
}
