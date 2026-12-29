//! State type representing an entity's current state

use std::borrow::Cow;
use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::{Context, EntityId, EntityIdError};

/// A dictionary could not be restored as a State.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum StateFromDictError {
    #[error("expected a state dictionary")]
    NotObject,
    #[error("invalid state dictionary field {0}")]
    InvalidField(&'static str),
    #[error(transparent)]
    InvalidEntityId(#[from] EntityIdError),
}

/// Represents the state of an entity at a point in time
///
/// State includes the entity's current value (as a string), any associated
/// attributes, and timestamps for when the state was last changed, updated,
/// and reported.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "StateRecord")]
pub struct State {
    /// The entity this state belongs to
    pub entity_id: EntityId,

    /// The state value (e.g., "on", "off", "23.5", "unavailable")
    pub state: String,

    /// Additional attributes associated with the state
    #[serde(default)]
    pub attributes: HashMap<String, serde_json::Value>,

    /// When the state was last changed (different from previous state)
    pub last_changed: DateTime<Utc>,

    /// When the state was last updated (even if value didn't change)
    pub last_updated: DateTime<Utc>,

    /// When the state was last reported by the integration
    ///
    /// A materialized state's report time cannot be cleared.
    ///
    /// ```compile_fail
    /// use ha_core::State;
    ///
    /// fn clear_report_time(state: &mut State) {
    ///     state.last_reported = None;
    /// }
    /// ```
    pub last_reported: DateTime<Utc>,

    /// Context of the change that created this state
    pub context: Context,
}

// Legacy serde input can omit the report time. Resolve it before creating a State.
#[derive(Deserialize)]
#[serde(rename = "State")]
struct StateRecord {
    entity_id: EntityId,
    state: String,
    #[serde(default)]
    attributes: HashMap<String, serde_json::Value>,
    last_changed: DateTime<Utc>,
    last_updated: DateTime<Utc>,
    #[serde(default)]
    last_reported: Option<DateTime<Utc>>,
    context: Context,
}

impl From<StateRecord> for State {
    fn from(record: StateRecord) -> Self {
        Self {
            entity_id: record.entity_id,
            state: record.state,
            attributes: record.attributes,
            last_changed: record.last_changed,
            last_updated: record.last_updated,
            last_reported: record.last_reported.unwrap_or(record.last_updated),
            context: record.context,
        }
    }
}

impl State {
    /// Display name for a state with an optional string friendly name.
    pub fn name(&self) -> Cow<'_, str> {
        match self.attributes.get("friendly_name").and_then(Value::as_str) {
            Some(name) if !name.is_empty() => Cow::Borrowed(name),
            _ => Cow::Owned(self.entity_id.object_id().replace('_', " ")),
        }
    }

    /// Home Assistant's State dictionary with explicit UTC offsets.
    pub fn as_dict(&self) -> Value {
        self.dictionary("+00:00")
    }

    /// Restore a UTC State dictionary using caller-supplied defaults.
    ///
    /// Null and dictionaries missing either required key return no State.
    /// Missing timestamps default in order: reported to `now`, updated to
    /// reported, and changed to updated. A missing or empty context ID uses
    /// `default_context_id`. Unknown keys are ignored.
    ///
    /// # Errors
    /// Returns a typed error for an invalid entity ID or malformed dictionary
    /// fields. Timestamp strings must use a UTC offset.
    pub fn from_dict(
        dictionary: &Value,
        now: DateTime<Utc>,
        default_context_id: &str,
    ) -> Result<Option<Self>, StateFromDictError> {
        if dictionary.is_null() {
            return Ok(None);
        }
        let dictionary = dictionary
            .as_object()
            .ok_or(StateFromDictError::NotObject)?;
        let (Some(entity_id), Some(state)) = (dictionary.get("entity_id"), dictionary.get("state"))
        else {
            return Ok(None);
        };
        let entity_id = entity_id
            .as_str()
            .ok_or(StateFromDictError::InvalidField("entity_id"))?
            .parse()?;
        let state = state
            .as_str()
            .ok_or(StateFromDictError::InvalidField("state"))?
            .to_owned();
        let attributes =
            optional_dict_field(dictionary.get("attributes"), "attributes", Value::as_object)?
                .map_or_else(HashMap::new, |attributes| {
                    attributes
                        .iter()
                        .map(|(key, value)| (key.clone(), value.clone()))
                        .collect()
                });

        let timestamp = |key| {
            optional_dict_field(dictionary.get(key), key, |value| {
                let time = DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
                (time.offset().local_minus_utc() == 0).then(|| time.with_timezone(&Utc))
            })
        };
        let last_reported = timestamp("last_reported")?.unwrap_or(now);
        let last_updated = timestamp("last_updated")?.unwrap_or(last_reported);
        let last_changed = timestamp("last_changed")?.unwrap_or(last_updated);

        let context = optional_dict_field(dictionary.get("context"), "context", Value::as_object)?;
        let context_string = |key, field| {
            optional_dict_field(
                context.and_then(|context| context.get(key)),
                field,
                Value::as_str,
            )
        };
        let context = Context {
            id: context_string("id", "context.id")?
                .filter(|id| !id.is_empty())
                .unwrap_or(default_context_id)
                .to_owned(),
            parent_id: context_string("parent_id", "context.parent_id")?.map(str::to_owned),
            user_id: context_string("user_id", "context.user_id")?.map(str::to_owned),
        };

        Ok(Some(Self {
            entity_id,
            state,
            attributes,
            last_changed,
            last_updated,
            last_reported,
            context,
        }))
    }

    /// Preserve the clock readings of a state supplied without a time zone.
    pub fn as_naive_dict(&self) -> Value {
        self.dictionary("")
    }

    fn dictionary(&self, offset: &str) -> Value {
        // datetime.isoformat() prints either zero or six fractional digits.
        let isoformat = |time: DateTime<Utc>| {
            let format = if time.timestamp_subsec_micros() == 0 {
                "%Y-%m-%dT%H:%M:%S"
            } else {
                "%Y-%m-%dT%H:%M:%S%.6f"
            };
            format!("{}{offset}", time.format(format))
        };
        json!({
            "entity_id": self.entity_id,
            "state": self.state,
            "attributes": self.attributes,
            "last_changed": isoformat(self.last_changed),
            "last_updated": isoformat(self.last_updated),
            "last_reported": isoformat(self.last_reported),
            "context": {
                "id": self.context.id,
                "parent_id": self.context.parent_id,
                "user_id": self.context.user_id,
            },
        })
    }

    /// Create a new state with current timestamp
    pub fn new(
        entity_id: EntityId,
        state: impl Into<String>,
        attributes: HashMap<String, serde_json::Value>,
        context: Context,
    ) -> Self {
        let now = Utc::now();
        Self {
            entity_id,
            state: state.into(),
            attributes,
            last_changed: now,
            last_updated: now,
            last_reported: now,
            context,
        }
    }

    /// Create an updated state, preserving last_changed if state value is the same
    pub fn with_update(
        &self,
        new_state: impl Into<String>,
        new_attributes: HashMap<String, serde_json::Value>,
        context: Context,
    ) -> Self {
        let now = Utc::now();
        let new_state = new_state.into();
        let state_changed = self.state != new_state;

        Self {
            entity_id: self.entity_id.clone(),
            state: new_state,
            attributes: new_attributes,
            last_changed: if state_changed {
                now
            } else {
                self.last_changed
            },
            last_updated: now,
            last_reported: now,
            context,
        }
    }

    /// Check if the state value represents an unavailable entity
    pub fn is_unavailable(&self) -> bool {
        self.state == crate::STATE_UNAVAILABLE
    }

    /// Check if the state value represents an unknown state
    pub fn is_unknown(&self) -> bool {
        self.state == crate::STATE_UNKNOWN
    }

    /// Get an attribute value by key
    pub fn attribute<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        self.attributes
            .get(key)
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }
}

fn optional_dict_field<'a, T>(
    value: Option<&'a Value>,
    field: &'static str,
    parse: impl FnOnce(&'a Value) -> Option<T>,
) -> Result<Option<T>, StateFromDictError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => parse(value)
            .map(Some)
            .ok_or(StateFromDictError::InvalidField(field)),
    }
}

impl PartialEq for State {
    fn eq(&self, other: &Self) -> bool {
        // Two states are equal if they have the same entity_id, state value, and attributes
        // Timestamps and context are not compared
        self.entity_id == other.entity_id
            && self.state == other.state
            && self.attributes == other.attributes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // HA 2026.12.4, tests/test_core.py::test_state_as_dict, with a fixed context ID.
    fn sample() -> State {
        let time = "1984-12-08T12:00:00Z".parse().unwrap();
        State {
            entity_id: "happy.happy".parse().unwrap(),
            state: "on".into(),
            attributes: HashMap::from([("pig".into(), json!("dog"))]),
            last_changed: time,
            last_updated: time,
            last_reported: time,
            context: Context::with_id("01H0D6K3RFJAYAV2093ZW30PCW"),
        }
    }

    #[test]
    fn explicit_names_preserve_whitespace_and_underscores() {
        let mut state = sample();
        for name in ["Some Unique Name", "Entrée_北", "  "] {
            state.attributes.insert("friendly_name".into(), json!(name));
            assert_eq!(state.name(), name);
        }
    }

    #[test]
    fn missing_or_empty_name_uses_only_the_object_id() {
        let mut state = sample();
        state.entity_id = "some_domain.hello_world_again".parse().unwrap();
        assert_eq!(state.name(), "hello world again");
        for value in [Value::Null, json!("")] {
            state.attributes.insert("friendly_name".into(), value);
            assert_eq!(state.name(), "hello world again");
        }
    }

    #[test]
    fn naive_dictionary_keeps_null_context_and_no_offset() {
        let state = sample();
        let expected = json!({
            "entity_id": "happy.happy",
            "state": "on",
            "attributes": {"pig": "dog"},
            "last_changed": "1984-12-08T12:00:00",
            "last_updated": "1984-12-08T12:00:00",
            "last_reported": "1984-12-08T12:00:00",
            "context": {"id": state.context.id, "parent_id": null, "user_id": null},
        });
        assert_eq!(state.as_naive_dict(), expected);
        assert_eq!(state.as_naive_dict(), expected);
    }

    #[test]
    fn utc_dictionary_preserves_distinct_times_and_context() {
        let mut state = sample();
        state.last_updated = "1984-12-08T12:00:01.123Z".parse().unwrap();
        state.last_reported = "1984-12-08T12:00:02.000001Z".parse().unwrap();
        state.context.parent_id = Some("parent".into());
        state.context.user_id = Some("user".into());
        let dict = state.as_dict();
        assert_eq!(dict["last_changed"], "1984-12-08T12:00:00+00:00");
        assert_eq!(dict["last_updated"], "1984-12-08T12:00:01.123000+00:00");
        assert_eq!(dict["last_reported"], "1984-12-08T12:00:02.000001+00:00");
        assert_eq!(dict["context"]["parent_id"], "parent");
        assert_eq!(dict["context"]["user_id"], "user");
    }

    // Fixed caller inputs, deliberately distinct from the supplied state data.
    fn restore(dictionary: &Value) -> Result<Option<State>, StateFromDictError> {
        State::from_dict(
            dictionary,
            "2026-12-28T12:30:00Z".parse().unwrap(),
            "default-context",
        )
    }

    #[test]
    fn restore_preserves_the_complete_utc_dictionary() {
        // The pinned dictionary conversion cases, with distinct timestamps to catch swaps.
        let mut original = sample();
        original.last_updated = "1984-12-08T12:00:01.123Z".parse().unwrap();
        original.last_reported = "1984-12-08T12:00:02.000001Z".parse().unwrap();
        original.context = Context {
            id: "id".into(),
            parent_id: Some("parent".into()),
            user_id: Some("user".into()),
        };
        let dictionary = original.as_dict();
        let restored = restore(&dictionary).unwrap().unwrap();
        assert_eq!(restored.as_dict(), dictionary);
    }

    #[test]
    fn restore_round_trips_a_context_id_with_null_parent_and_user() {
        let dictionary = sample().as_dict();
        assert_eq!(
            dictionary["context"],
            json!({"id": "01H0D6K3RFJAYAV2093ZW30PCW", "parent_id": null, "user_id": null})
        );
        let restored = restore(&dictionary).unwrap().unwrap();
        assert_eq!(restored.as_dict(), dictionary);
    }

    #[test]
    fn restore_returns_no_state_for_null_or_missing_required_keys() {
        for dictionary in [
            Value::Null,
            json!({"state": "yes"}),
            json!({"entity_id": "yes"}),
        ] {
            assert!(restore(&dictionary).unwrap().is_none(), "{dictionary}");
        }
    }

    #[test]
    fn restore_keeps_partial_context_id_and_ignores_unknown_keys() {
        let restored = restore(&json!({
            "entity_id": "light.kitchen",
            "state": "on",
            "context": {"id": "123", "non-existing": "crash"},
        }))
        .unwrap()
        .unwrap();
        assert_eq!(
            restored.as_dict()["context"],
            json!({"id": "123", "parent_id": null, "user_id": null})
        );
    }

    #[test]
    fn restore_uses_the_explicit_clock_and_context_id_when_omitted() {
        let dictionary = json!({"entity_id": "light.kitchen", "state": "on"});
        for (now, context_id) in [
            ("2026-12-28T12:30:00+00:00", "default-context"),
            ("2026-12-28T12:31:00+00:00", "another-context"),
        ] {
            let restored = State::from_dict(&dictionary, now.parse().unwrap(), context_id)
                .unwrap()
                .unwrap();
            assert_eq!(
                restored.as_dict(),
                json!({
                    "entity_id": "light.kitchen",
                    "state": "on",
                    "attributes": {},
                    "last_changed": now,
                    "last_updated": now,
                    "last_reported": now,
                    "context": {"id": context_id, "parent_id": null, "user_id": null},
                })
            );
        }
    }

    #[test]
    fn restore_with_only_updated_defaults_reported_to_clock_and_changed_to_updated() {
        let updated = "1984-12-08T11:00:00+00:00";
        let now = "2026-12-28T12:30:00+00:00";
        let dictionary = json!({
            "entity_id": "light.kitchen",
            "state": "on",
            "last_updated": updated,
        });
        let restored = State::from_dict(&dictionary, now.parse().unwrap(), "default-context")
            .unwrap()
            .unwrap()
            .as_dict();
        assert_eq!(restored["last_reported"], now);
        assert_eq!(restored["last_updated"], updated);
        assert_eq!(restored["last_changed"], updated);
    }

    #[test]
    fn restore_defaults_updated_to_reported_and_changed_to_updated() {
        let mut dictionary = json!({
            "entity_id": "light.kitchen",
            "state": "on",
            "last_reported": "1984-12-08T12:00:00+00:00",
        });
        let restored = restore(&dictionary).unwrap().unwrap().as_dict();
        assert_eq!(restored["last_updated"], "1984-12-08T12:00:00+00:00");
        assert_eq!(restored["last_changed"], "1984-12-08T12:00:00+00:00");

        dictionary["last_updated"] = json!("1984-12-08T11:00:00+00:00");
        let restored = restore(&dictionary).unwrap().unwrap().as_dict();
        assert_eq!(restored["last_changed"], "1984-12-08T11:00:00+00:00");
    }

    #[test]
    fn restore_rejects_malformed_required_fields_with_typed_errors() {
        assert_eq!(
            restore(&json!({"entity_id": 42, "state": "on"})).unwrap_err(),
            StateFromDictError::InvalidField("entity_id")
        );
        assert_eq!(
            restore(&json!({"entity_id": "invalid", "state": "on"})).unwrap_err(),
            StateFromDictError::InvalidEntityId(EntityIdError::InvalidFormat)
        );
        assert_eq!(
            restore(&json!({"entity_id": "light.kitchen", "state": 42})).unwrap_err(),
            StateFromDictError::InvalidField("state")
        );
    }

    // The legacy serde shape covered by the original omission test, with
    // distinct change and update times to distinguish their fallback behavior.
    fn legacy_state_record() -> Value {
        json!({
            "entity_id": "happy.happy",
            "state": "on",
            "attributes": {"pig": "dog"},
            "last_changed": "1984-12-08T11:00:00Z",
            "last_updated": "1984-12-08T12:00:00Z",
            "context": {"id": "legacy-context"},
        })
    }

    fn assert_legacy_report_time_uses_update_time(mut record: Value) {
        let state: State = serde_json::from_value(record.clone()).unwrap();
        record["last_reported"] = json!("1984-12-08T12:00:00Z");
        assert_eq!(json!(state.last_reported), record["last_reported"]);
        assert_eq!(serde_json::to_value(&state).unwrap(), record);
        assert_eq!(
            state.as_dict()["last_reported"],
            "1984-12-08T12:00:00+00:00"
        );
    }

    #[test]
    fn legacy_serde_resolves_an_omitted_report_time_from_the_update_time() {
        assert_legacy_report_time_uses_update_time(legacy_state_record());
    }

    #[test]
    fn legacy_serde_resolves_a_null_report_time_from_the_update_time() {
        let mut record = legacy_state_record();
        record["last_reported"] = Value::Null;
        assert_legacy_report_time_uses_update_time(record);
    }

    #[test]
    fn restore_preserves_explicit_unordered_timestamps_in_both_input_formats() {
        let mut legacy = legacy_state_record();
        legacy["last_reported"] = json!("1984-12-08T10:00:00Z");
        let mut dictionary = sample().as_dict();
        dictionary["last_changed"] = json!("1984-12-08T11:00:00+00:00");
        dictionary["last_updated"] = json!("1984-12-08T12:00:00+00:00");
        dictionary["last_reported"] = json!("1984-12-08T10:00:00+00:00");

        let from_serde: State = serde_json::from_value(legacy.clone()).unwrap();
        assert_eq!(serde_json::to_value(from_serde).unwrap(), legacy);
        let from_dict = restore(&dictionary).unwrap().unwrap();
        assert_eq!(from_dict.as_dict(), dictionary);
    }

    #[test]
    fn legacy_serde_rejects_missing_required_and_malformed_report_times() {
        for field in ["last_changed", "last_updated"] {
            let mut record = legacy_state_record();
            record.as_object_mut().unwrap().remove(field);
            assert!(serde_json::from_value::<State>(record).is_err(), "{field}");
        }
        let mut record = legacy_state_record();
        record["last_reported"] = json!("invalid");
        assert!(serde_json::from_value::<State>(record).is_err());
    }
}
