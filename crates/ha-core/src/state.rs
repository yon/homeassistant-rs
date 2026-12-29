//! State type representing an entity's current state

use std::borrow::Cow;
use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{Context, EntityId};

/// Represents the state of an entity at a point in time
///
/// State includes the entity's current value (as a string), any associated
/// attributes, and timestamps for when the state was last changed and updated.
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_reported: Option<DateTime<Utc>>,

    /// Context of the change that created this state
    pub context: Context,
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
            "last_reported": isoformat(self.last_reported.unwrap_or(self.last_updated)),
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
            last_reported: Some(now),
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
            last_reported: Some(now),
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
            last_reported: Some(time),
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
        state.last_reported = Some("1984-12-08T12:00:02.000001Z".parse().unwrap());
        state.context.parent_id = Some("parent".into());
        state.context.user_id = Some("user".into());
        let dict = state.as_dict();
        assert_eq!(dict["last_changed"], "1984-12-08T12:00:00+00:00");
        assert_eq!(dict["last_updated"], "1984-12-08T12:00:01.123000+00:00");
        assert_eq!(dict["last_reported"], "1984-12-08T12:00:02.000001+00:00");
        assert_eq!(dict["context"]["parent_id"], "parent");
        assert_eq!(dict["context"]["user_id"], "user");
    }

    #[test]
    fn legacy_serialization_still_omits_missing_fields() {
        let mut state = sample();
        state.last_reported = None;
        let legacy = serde_json::to_value(&state).unwrap();
        assert_eq!(legacy["last_updated"], "1984-12-08T12:00:00Z");
        assert_eq!(legacy["context"], json!({"id": state.context.id}));
        assert!(legacy.get("last_reported").is_none());
        assert_eq!(
            state.as_dict()["last_reported"],
            "1984-12-08T12:00:00+00:00"
        );
    }
}
