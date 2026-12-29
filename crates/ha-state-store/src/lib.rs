//! Entity state storage with domain indexing for Home Assistant
//!
//! This crate provides the StateStore, which tracks the current state of
//! all entities in Home Assistant. It maintains indices by domain for
//! efficient queries and fires STATE_CHANGED events on the event bus.

use dashmap::DashMap;
use ha_core::events::{StateChangedData, StateReportedData};
use ha_core::{Context, EntityId, State, MAX_STATE_LENGTH};
use ha_event_bus::EventBus;
use std::sync::Arc;
use tracing::{debug, instrument, trace, warn};

mod live_value;

use live_value::LiveStateValue;
pub use live_value::StateLengthError;

/// The state store tracks all entity states
///
/// The StateStore is responsible for:
/// - Storing the current state of all entities
/// - Maintaining a domain index for efficient domain-based queries
/// - Firing STATE_CHANGED events when states change
/// - Providing thread-safe concurrent access to states
pub struct StateStore {
    /// All entity states keyed by entity_id string
    states: DashMap<String, State>,
    /// Index of entity_ids by domain
    domain_index: DashMap<String, Vec<String>>,
    /// Event bus for firing state change events
    event_bus: Arc<EventBus>,
}

impl StateStore {
    /// Create a new state machine with the given event bus
    pub fn new(event_bus: Arc<EventBus>) -> Self {
        Self {
            states: DashMap::new(),
            domain_index: DashMap::new(),
            event_bus,
        }
    }

    /// Set the state of an entity
    ///
    /// If the entity already has a state, the `last_changed` timestamp will
    /// only be updated if the state value actually changed (or `force_update` is true).
    ///
    /// If the state is unchanged and attributes are the same, fires a STATE_REPORTED
    /// event instead of STATE_CHANGED. If `force_update` is true, always fires
    /// STATE_CHANGED and updates `last_changed`.
    ///
    /// If the state value exceeds MAX_STATE_LENGTH (255), it is replaced with
    /// STATE_UNKNOWN ("unknown") and a warning is logged.
    #[instrument(skip(self, state, attributes, context), fields(entity_id = %entity_id))]
    pub fn set(
        &self,
        entity_id: EntityId,
        state: impl Into<String>,
        attributes: std::collections::HashMap<String, serde_json::Value>,
        context: Context,
    ) -> State {
        self.set_internal(entity_id, state, attributes, context, false)
    }

    /// Set the state of an entity with force_update option
    ///
    /// When `force_update` is true, `last_changed` is always updated even if
    /// the state value hasn't changed.
    #[instrument(skip(self, state, attributes, context), fields(entity_id = %entity_id))]
    pub fn set_with_force(
        &self,
        entity_id: EntityId,
        state: impl Into<String>,
        attributes: std::collections::HashMap<String, serde_json::Value>,
        context: Context,
        force_update: bool,
    ) -> State {
        self.set_internal(entity_id, state, attributes, context, force_update)
    }

    /// Apply a public write, rejecting an overlong state before any mutation.
    ///
    /// # Errors
    /// Returns an error when the value exceeds the live state character limit.
    #[instrument(skip(self, state, attributes, context), fields(entity_id = %entity_id))]
    pub fn try_set(
        &self,
        entity_id: EntityId,
        state: impl Into<String>,
        attributes: std::collections::HashMap<String, serde_json::Value>,
        context: Context,
        force_update: bool,
    ) -> Result<State, StateLengthError> {
        let state = LiveStateValue::validate(state.into())?;
        Ok(self.commit(entity_id, state, attributes, context, force_update))
    }

    /// Internal writes log invalid input and substitute a valid fallback.
    fn set_internal(
        &self,
        entity_id: EntityId,
        state: impl Into<String>,
        attributes: std::collections::HashMap<String, serde_json::Value>,
        context: Context,
        force_update: bool,
    ) -> State {
        let state = LiveStateValue::validate(state.into()).unwrap_or_else(|error| {
            warn!(
                entity_id = %entity_id,
                state_length = error.length(),
                max_length = MAX_STATE_LENGTH,
                "State exceeds maximum length, falling back to unknown"
            );
            LiveStateValue::unknown_fallback()
        });
        self.commit(entity_id, state, attributes, context, force_update)
    }

    fn commit(
        &self,
        entity_id: EntityId,
        state: LiveStateValue,
        attributes: std::collections::HashMap<String, serde_json::Value>,
        context: Context,
        force_update: bool,
    ) -> State {
        let entity_id_str = entity_id.to_string();
        let domain = entity_id.domain().to_string();
        let (state_str, fell_back) = state.into_parts();

        let old_state = self.states.get(&entity_id_str).map(|s| s.clone());

        // A substituted value is not an unchanged report of the original input.
        let same_state = old_state
            .as_ref()
            .map(|s| s.state == state_str && !force_update && !fell_back)
            .unwrap_or(false);
        let same_attr = old_state
            .as_ref()
            .map(|s| s.attributes == attributes)
            .unwrap_or(false);

        // If state and attributes are unchanged, fire STATE_REPORTED and return
        if same_state && same_attr {
            // safe: same_state/same_attr can only be true when old_state is Some
            let Some(existing) = old_state.as_ref() else {
                unreachable!("same_state && same_attr implies old_state is Some");
            };
            let old_last_reported = existing.last_reported;
            let now = chrono::Utc::now();

            // Update last_reported on the existing state
            let mut updated = existing.clone();
            updated.last_reported = now;
            self.states.insert(entity_id_str.clone(), updated.clone());

            debug!(
                state = %updated.state,
                "State unchanged, firing STATE_REPORTED"
            );

            // Fire STATE_REPORTED event
            let event_data = StateReportedData {
                entity_id,
                new_state: updated.clone(),
                old_last_reported: Some(old_last_reported),
                last_reported: now,
            };
            self.event_bus.fire_typed(event_data, context);

            return updated;
        }

        let new_state = match &old_state {
            Some(existing) => {
                if force_update {
                    // Force update: always update last_changed
                    State::new(entity_id.clone(), state_str, attributes, context.clone())
                } else {
                    existing.with_update(state_str, attributes, context.clone())
                }
            }
            None => State::new(entity_id.clone(), state_str, attributes, context.clone()),
        };

        debug!(
            state = %new_state.state,
            changed = old_state.as_ref().map(|s| s.state != new_state.state).unwrap_or(true),
            force_update = force_update,
            "Setting entity state"
        );

        // Update state
        self.states.insert(entity_id_str.clone(), new_state.clone());

        // Update domain index if this is a new entity
        if old_state.is_none() {
            self.domain_index
                .entry(domain)
                .or_default()
                .push(entity_id_str);
        }

        // Fire STATE_CHANGED event
        let event_data = StateChangedData {
            entity_id,
            old_state,
            new_state: Some(new_state.clone()),
        };
        self.event_bus.fire_typed(event_data, context);

        new_state
    }

    /// Get the current state of an entity
    pub fn get(&self, entity_id: &str) -> Option<State> {
        self.states.get(entity_id).map(|s| s.clone())
    }

    /// Get the state value as a string, or None if entity doesn't exist
    pub fn get_state(&self, entity_id: &str) -> Option<String> {
        self.states.get(entity_id).map(|s| s.state.clone())
    }

    /// Check if an entity is in a specific state
    pub fn is_state(&self, entity_id: &str, state: &str) -> bool {
        self.get_state(entity_id).as_deref() == Some(state)
    }

    /// Get all entity IDs for a domain
    pub fn entity_ids(&self, domain: &str) -> Vec<String> {
        self.domain_index
            .get(domain)
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    /// Get all states for a domain
    pub fn domain_states(&self, domain: &str) -> Vec<State> {
        self.entity_ids(domain)
            .iter()
            .filter_map(|id| self.get(id))
            .collect()
    }

    /// Get all entity IDs
    pub fn all_entity_ids(&self) -> Vec<String> {
        self.states.iter().map(|r| r.key().clone()).collect()
    }

    /// Get all states
    pub fn all(&self) -> Vec<State> {
        self.states.iter().map(|r| r.value().clone()).collect()
    }

    /// Get all unique domains
    pub fn domains(&self) -> Vec<String> {
        self.domain_index.iter().map(|r| r.key().clone()).collect()
    }

    /// Remove an entity's state
    ///
    /// Fires a STATE_CHANGED event with the old state and None for new_state.
    #[instrument(skip(self, context), fields(entity_id = %entity_id))]
    pub fn remove(&self, entity_id: &EntityId, context: Context) -> Option<State> {
        let entity_id_str = entity_id.to_string();
        let domain = entity_id.domain();

        let old_state = self.states.remove(&entity_id_str).map(|(_, s)| s);

        if let Some(ref state) = old_state {
            trace!("Removing entity state");

            // Update domain index
            if let Some(mut ids) = self.domain_index.get_mut(domain) {
                ids.retain(|id| id != &entity_id_str);
            }

            // Fire STATE_CHANGED event with None for new_state
            let event_data = StateChangedData {
                entity_id: entity_id.clone(),
                old_state: Some(state.clone()),
                new_state: None,
            };
            self.event_bus.fire_typed(event_data, context);
        }

        old_state
    }

    /// Get the total number of entities
    pub fn entity_count(&self) -> usize {
        self.states.len()
    }
}

/// Thread-safe wrapper for StateStore
pub type SharedStateStore = Arc<StateStore>;

#[cfg(test)]
mod tests {
    use super::*;
    use ha_core::STATE_UNKNOWN;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    use tracing::{field, span, Event, Level, Metadata, Subscriber};

    struct FallbackWarning(Arc<AtomicBool>);

    impl Subscriber for FallbackWarning {
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            metadata.is_event()
                && *metadata.level() == Level::WARN
                && metadata.target() == env!("CARGO_CRATE_NAME")
        }

        fn new_span(&self, _: &span::Attributes<'_>) -> span::Id {
            unreachable!("the test subscriber only enables events")
        }

        fn record(&self, _: &span::Id, _: &span::Record<'_>) {}
        fn record_follows_from(&self, _: &span::Id, _: &span::Id) {}
        fn enter(&self, _: &span::Id) {}
        fn exit(&self, _: &span::Id) {}

        fn event(&self, event: &Event<'_>) {
            #[derive(Default)]
            struct Fields {
                entity: bool,
                length: bool,
                fallback: bool,
            }

            impl field::Visit for Fields {
                fn record_debug(&mut self, field: &field::Field, value: &dyn std::fmt::Debug) {
                    match field.name() {
                        "entity_id" => self.entity = format!("{value:?}") == "sensor.long",
                        "state_length" => self.length = format!("{value:?}") == "256",
                        "message" => self.fallback = format!("{value:?}").contains("unknown"),
                        _ => {}
                    }
                }
            }

            let mut fields = Fields::default();
            event.record(&mut fields);
            if fields.entity && fields.length && fields.fallback {
                self.0.store(true, Ordering::Relaxed);
            }
        }
    }

    fn test_store() -> StateStore {
        let event_bus = Arc::new(EventBus::new());
        StateStore::new(event_bus)
    }

    fn entity_id(id: &str) -> EntityId {
        let parts: Vec<&str> = id.splitn(2, '.').collect();
        EntityId::new(parts[0], parts[1]).expect("valid entity id")
    }

    #[test]
    fn set_and_get_entity_state() {
        let store = test_store();
        let id = entity_id("light.living_room");
        store.set(id, "on", HashMap::new(), Context::default());
        let state = store.get("light.living_room").expect("should exist");
        assert_eq!(state.state, "on");
    }

    #[test]
    fn get_nonexistent_returns_none() {
        let store = test_store();
        assert!(store.get("light.nonexistent").is_none());
    }

    #[test]
    fn get_state_returns_string() {
        let store = test_store();
        let id = entity_id("sensor.temperature");
        store.set(id, "22.5", HashMap::new(), Context::default());
        assert_eq!(
            store.get_state("sensor.temperature").as_deref(),
            Some("22.5")
        );
    }

    #[test]
    fn is_state_matches_correctly() {
        let store = test_store();
        let id = entity_id("switch.fan");
        store.set(id, "off", HashMap::new(), Context::default());
        assert!(store.is_state("switch.fan", "off"));
        assert!(!store.is_state("switch.fan", "on"));
        assert!(!store.is_state("switch.nonexistent", "off"));
    }

    #[test]
    fn domain_index_tracks_entities() {
        let store = test_store();
        store.set(
            entity_id("light.a"),
            "on",
            HashMap::new(),
            Context::default(),
        );
        store.set(
            entity_id("light.b"),
            "off",
            HashMap::new(),
            Context::default(),
        );
        store.set(
            entity_id("sensor.c"),
            "42",
            HashMap::new(),
            Context::default(),
        );

        let light_ids = store.entity_ids("light");
        assert_eq!(light_ids.len(), 2);
        assert!(light_ids.contains(&"light.a".to_string()));
        assert!(light_ids.contains(&"light.b".to_string()));

        let sensor_ids = store.entity_ids("sensor");
        assert_eq!(sensor_ids.len(), 1);
    }

    #[test]
    fn domain_states_returns_states_for_domain() {
        let store = test_store();
        store.set(
            entity_id("light.a"),
            "on",
            HashMap::new(),
            Context::default(),
        );
        store.set(
            entity_id("light.b"),
            "off",
            HashMap::new(),
            Context::default(),
        );

        let states = store.domain_states("light");
        assert_eq!(states.len(), 2);
    }

    #[test]
    fn all_entity_ids_returns_all() {
        let store = test_store();
        store.set(
            entity_id("light.a"),
            "on",
            HashMap::new(),
            Context::default(),
        );
        store.set(
            entity_id("sensor.b"),
            "42",
            HashMap::new(),
            Context::default(),
        );
        assert_eq!(store.all_entity_ids().len(), 2);
    }

    #[test]
    fn entity_count_tracks_entities() {
        let store = test_store();
        assert_eq!(store.entity_count(), 0);
        store.set(
            entity_id("light.a"),
            "on",
            HashMap::new(),
            Context::default(),
        );
        assert_eq!(store.entity_count(), 1);
    }

    #[test]
    fn remove_entity_removes_state() {
        let store = test_store();
        let id = entity_id("light.a");
        store.set(id.clone(), "on", HashMap::new(), Context::default());
        assert_eq!(store.entity_count(), 1);

        let removed = store.remove(&id, Context::default());
        assert!(removed.is_some());
        assert_eq!(removed.unwrap().state, "on");
        assert_eq!(store.entity_count(), 0);
        assert!(store.get("light.a").is_none());
    }

    #[test]
    fn remove_nonexistent_returns_none() {
        let store = test_store();
        let id = entity_id("light.nonexistent");
        assert!(store.remove(&id, Context::default()).is_none());
    }

    #[test]
    fn internal_write_warns_and_stores_unknown_for_256_ascii_characters() {
        let store = test_store();
        for force in [false, true] {
            let id = entity_id("sensor.long");
            let long_state = "x".repeat(256);
            let warning = Arc::new(AtomicBool::new(false));
            tracing::subscriber::with_default(FallbackWarning(warning.clone()), || {
                if force {
                    store.set_with_force(id, long_state, HashMap::new(), Context::default(), true);
                } else {
                    store.set(id, long_state, HashMap::new(), Context::default());
                }
            });

            let state = store.get("sensor.long").expect("should exist");
            assert_eq!(state.state, STATE_UNKNOWN);
            assert!(
                warning.load(Ordering::Relaxed),
                "the fallback warning must identify the entity and original length"
            );
        }
    }

    #[test]
    fn dictionary_restore_preserves_256_ascii_characters() {
        let value = "x".repeat(256);
        let dictionary = serde_json::json!({ "entity_id": "sensor.long", "state": value });
        let restored = State::from_dict(&dictionary, chrono::DateTime::UNIX_EPOCH, "context")
            .expect("valid snapshot")
            .expect("snapshot has a state");

        assert_eq!(restored.state, value);
    }

    #[test]
    fn internal_write_preserves_255_multibyte_characters() {
        let store = test_store();
        let state = "é".repeat(MAX_STATE_LENGTH);
        store.set(
            entity_id("light.bowl"),
            &state,
            HashMap::new(),
            Context::default(),
        );
        assert_eq!(
            store.get_state("light.bowl").as_deref(),
            Some(state.as_str())
        );
    }

    #[test]
    fn unchanged_state_and_attrs_updates_last_reported() {
        let store = test_store();
        let id = entity_id("sensor.temp");
        let attrs = HashMap::new();

        // First set
        let first = store.set(id.clone(), "22", attrs.clone(), Context::default());
        let first_reported = first.last_reported;

        // Set again with same state+attrs
        std::thread::sleep(std::time::Duration::from_millis(10));
        let second = store.set(id, "22", attrs, Context::default());

        // last_reported should be updated
        assert!(
            second.last_reported > first_reported,
            "last_reported should advance on unchanged state"
        );
        // last_changed should NOT change
        assert_eq!(first.last_changed, second.last_changed);
    }

    #[test]
    fn domains_returns_unique_domains() {
        let store = test_store();
        store.set(
            entity_id("light.a"),
            "on",
            HashMap::new(),
            Context::default(),
        );
        store.set(
            entity_id("light.b"),
            "off",
            HashMap::new(),
            Context::default(),
        );
        store.set(
            entity_id("sensor.c"),
            "42",
            HashMap::new(),
            Context::default(),
        );

        let domains = store.domains();
        assert_eq!(domains.len(), 2);
    }
}
