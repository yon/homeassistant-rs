//! Typed inputs for Home Assistant's entity configuration validators.

use crate::draft_input::{DraftInput, DraftKind};
use crate::template_validation::{
    decimal_digit, python_float_text, python_whitespace, write_python_quoted,
};
use serde::{Serialize, Serializer};
use std::borrow::Cow;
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
    /// Borrow the checked draft name if this is a named entity reference.
    pub fn as_entity_id(&self) -> Option<&ConfigEntityName> {
        match &self.0 {
            Reference::Entity(name) => Some(name),
            Reference::Registry(_) => None,
        }
    }

    /// Whether this is a named entity ID rather than a registry entry ID.
    pub fn is_entity_id(&self) -> bool {
        self.as_entity_id().is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
enum Reference {
    Entity(ConfigEntityName),
    Registry(RegistryEntryId),
}

/// A checked name in a configuration draft, with no runtime resolution.
///
/// ```compile_fail
/// use ha_core::entity_config::ConfigEntityName;
/// let _ = ConfigEntityName("unchecked".into());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct ConfigEntityName(String);

impl ConfigEntityName {
    /// Borrow the canonical spelling of this checked draft name.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Borrow the domain of this checked draft name.
    pub fn domain(&self) -> &str {
        self.0
            .split_once('.')
            .expect("checked entity name has a domain")
            .0
    }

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
    #[error("Entity ID {0} is an invalid entity ID")]
    InvalidEntity(String),
    #[error("Entity {0} is neither a valid entity ID nor a valid UUID")]
    InvalidReference(String),
    #[error("Expected exactly 1 entity, got {0}")]
    Cardinality(usize),
    #[error("Entity ID '{name}' does not belong to domain '{domain}'", name = .entity.0)]
    Domain {
        entity: ConfigEntityName,
        domain: String,
    },
    #[error("string value is None")]
    NullString,
    #[error("value should be a string")]
    NotString,
}

/// An entire selection, independent of a field's presence or runtime resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Composite<T> {
    All,
    None,
    Explicit(Vec<T>),
}

impl<T: Serialize> Serialize for Composite<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => serializer.serialize_str("all"),
            Self::Explicit(items) => items.serialize(serializer),
            Self::None => serializer.serialize_str("none"),
        }
    }
}

/// A composite rejection with location only for members of an original array.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum CompositeInputError {
    #[error("{error}")]
    ArrayMember { index: usize, error: InputError },
    #[error(transparent)]
    Input(#[from] InputError),
}

impl From<CompositeInputError> for InputError {
    fn from(error: CompositeInputError) -> Self {
        match error {
            CompositeInputError::ArrayMember { error, .. } | CompositeInputError::Input(error) => {
                error
            }
        }
    }
}

/// Allowed domains with the original argument shape for diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowedDomains<'a> {
    Single(&'a str),
    List(&'a [&'a str]),
    Tuple(&'a [&'a str]),
}

impl AllowedDomains<'_> {
    fn names(&self) -> &[&str] {
        match self {
            Self::Single(name) => std::slice::from_ref(name),
            Self::List(names) | Self::Tuple(names) => names,
        }
    }

    fn describe(self) -> String {
        let (open, names, close) = match self {
            Self::List(names) => ('[', names, ']'),
            Self::Single(name) => return name.into(),
            Self::Tuple(names) => ('(', names, ')'),
        };
        let mut text = String::from(open);
        for (index, name) in names.iter().enumerate() {
            if index != 0 {
                text.push_str(", ");
            }
            write_python_quoted(name, &mut text);
        }
        if matches!(self, Self::Tuple([_])) {
            text.push(',');
        }
        text.push(close);
        text
    }
}

/// Check one configured name without trimming or splitting the input.
pub fn entity_id(value: &DraftInput) -> Result<ConfigEntityName, InputError> {
    entity_name(value.kind())
}

fn entity_name(value: DraftKind<'_>) -> Result<ConfigEntityName, InputError> {
    let text = match value {
        DraftKind::Array(_) | DraftKind::Object(_) => return Err(InputError::NotString),
        DraftKind::Bool(true) => Cow::Borrowed("True"),
        DraftKind::Bool(false) => Cow::Borrowed("False"),
        DraftKind::Null => return Err(InputError::NullString),
        DraftKind::Number(number) => Cow::Owned(number_text(number)),
        DraftKind::String(text) => Cow::Borrowed(text),
    };
    ConfigEntityName::parse(&text).ok_or_else(|| InputError::InvalidEntity(text.into_owned()))
}

/// Check configured names in source order.
pub fn entity_ids(value: &DraftInput) -> Result<Vec<ConfigEntityName>, InputError> {
    list(value, entity_name).map_err(Into::into)
}

/// Check a whole selection of configured names.
pub fn comp_entity_ids(value: &DraftInput) -> Result<Composite<ConfigEntityName>, InputError> {
    composite(value, entity_ids)
}

/// Check a whole selection of references, reporting failure at the list owner.
pub fn comp_entity_ids_or_uuids(
    value: &DraftInput,
) -> Result<Composite<EntityReference>, InputError> {
    comp_entity_ids_or_uuids_located(value).map_err(Into::into)
}

/// Check the same selection and retain the index of an invalid array member.
pub fn comp_entity_ids_or_uuids_located(
    value: &DraftInput,
) -> Result<Composite<EntityReference>, CompositeInputError> {
    composite(value, |value| list(value, reference))
}

/// Require exactly one configured name from the allowed domains.
pub fn entity_domain_with(
    value: &DraftInput,
    domains: AllowedDomains<'_>,
) -> Result<ConfigEntityName, InputError> {
    let mut ids = entities_domain_with(value, domains)?;
    if ids.len() != 1 {
        return Err(InputError::Cardinality(ids.len()));
    }
    Ok(ids.remove(0))
}

/// Check all names, then require that each belongs to an allowed domain.
pub fn entities_domain_with(
    value: &DraftInput,
    domains: AllowedDomains<'_>,
) -> Result<Vec<ConfigEntityName>, InputError> {
    let ids = entity_ids(value)?;
    for id in &ids {
        if !domains.names().contains(&id.domain()) {
            return Err(InputError::Domain {
                entity: id.clone(),
                domain: domains.describe(),
            });
        }
    }
    Ok(ids)
}

fn composite<T, E>(
    value: &DraftInput,
    validate: impl FnOnce(&DraftInput) -> Result<Vec<T>, E>,
) -> Result<Composite<T>, E> {
    match value.kind() {
        DraftKind::Null => Ok(Composite::None),
        DraftKind::String(text) if text.eq_ignore_ascii_case("none") => Ok(Composite::None),
        DraftKind::String(text) if text.eq_ignore_ascii_case("all") => Ok(Composite::All),
        _ => validate(value).map(Composite::Explicit),
    }
}

/// Validate one reference without CSV trimming, case-folding a registry ID or
/// resolving it against a running registry.
pub fn entity_id_or_uuid(value: &DraftInput) -> Result<EntityReference, InputError> {
    reference(value.kind())
}

fn reference(value: DraftKind<'_>) -> Result<EntityReference, InputError> {
    match value {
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
    list(value, reference).map_err(Into::into)
}

fn list<T>(
    value: &DraftInput,
    check: impl Fn(DraftKind<'_>) -> Result<T, InputError>,
) -> Result<Vec<T>, CompositeInputError> {
    match value.kind() {
        DraftKind::Array(values) => values
            .iter()
            .enumerate()
            .map(|(index, value)| {
                check(value.kind())
                    .map_err(|error| CompositeInputError::ArrayMember { index, error })
            })
            .collect(),
        DraftKind::Bool(_) | DraftKind::Number(_) => Err(InputError::NotIterable.into()),
        DraftKind::Null => Err(InputError::NullList.into()),
        DraftKind::Object(mapping) => mapping
            .keys()
            .map(|key| check(DraftKind::String(key)).map_err(Into::into))
            .collect(),
        DraftKind::String(csv) => csv
            .split(',')
            .map(|id| {
                check(DraftKind::String(id.trim_matches(python_whitespace))).map_err(Into::into)
            })
            .collect(),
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
