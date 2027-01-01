//! Condition types
//!
//! Conditions are state-based tests evaluated at trigger time.
//! All conditions must evaluate to true for actions to execute.

use chrono::{NaiveTime, Weekday};
use ha_core::EntityId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::time::Duration;
use thiserror::Error;

use crate::trigger::{EntityIdSpec, StateMatch};

pub mod config;

/// Condition errors
#[derive(Debug, Error)]
pub enum ConditionError {
    #[error("Invalid condition configuration: {0}")]
    InvalidConfig(String),

    #[error("Template error: {0}")]
    Template(String),

    #[error("Entity not found: {0}")]
    EntityNotFound(String),

    #[error("Invalid state value: {0}")]
    InvalidState(String),

    #[error("No native evaluator for device condition in domain {0}")]
    UnsupportedDevice(String),

    #[error("The native evaluator does not support state duration")]
    UnsupportedStateDuration,
}

/// Result type for condition operations
pub type ConditionResult<T> = Result<T, ConditionError>;

/// Condition definition
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "condition", rename_all = "snake_case")]
pub enum Condition {
    /// Check entity state
    State(StateCondition),

    /// Check numeric value thresholds
    NumericState(NumericStateCondition),

    /// Check current time
    Time(TimeCondition),

    /// Check sun position
    Sun(SunCondition),

    /// Check zone membership
    Zone(ZoneCondition),

    /// Evaluate a template
    Template(TemplateCondition),

    /// Check which trigger fired
    Trigger(TriggerCondition),

    /// All conditions must be true (AND)
    And(AndCondition),

    /// Any condition must be true (OR)
    Or(OrCondition),

    /// Condition must be false (NOT)
    Not(NotCondition),

    /// Check device condition (integration-specific)
    Device(DeviceCondition),
}

impl Condition {
    /// Create an AND condition
    pub fn and(conditions: Vec<Condition>) -> Self {
        Condition::And(AndCondition { conditions })
    }

    /// Create an OR condition
    pub fn or(conditions: Vec<Condition>) -> Self {
        Condition::Or(OrCondition { conditions })
    }

    /// Create a NOT condition
    // `not()` is a named constructor, not the bitwise `Not` trait from std::ops
    #[allow(clippy::should_implement_trait)]
    pub fn not(condition: Condition) -> Self {
        Condition::Not(NotCondition {
            condition: Box::new(condition),
        })
    }
}

/// State condition - check entity state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StateCondition {
    /// Entity IDs to check
    pub entity_id: EntityIdSpec,

    /// State to match (can be single or list)
    pub state: StateMatch,

    /// Attribute to check instead of state
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,

    /// Duration the state must have been held
    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        with = "crate::trigger::option_duration_serde"
    )]
    pub r#for: Option<Duration>,

    /// Native regex matching. The Home Assistant configuration schema does not admit this option.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub match_regex: bool,
}

/// A finite literal threshold in a numeric state condition.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(try_from = "f64", into = "f64")]
pub struct FiniteThreshold(f64);

impl TryFrom<f64> for FiniteThreshold {
    type Error = &'static str;

    fn try_from(value: f64) -> Result<Self, Self::Error> {
        if value.is_finite() {
            Ok(Self(value))
        } else {
            Err("nonfinite numeric state threshold")
        }
    }
}

impl From<FiniteThreshold> for f64 {
    fn from(value: FiniteThreshold) -> Self {
        value.0
    }
}

/// Numeric state threshold, either a literal or a reference to another entity.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NumericStateThreshold {
    Literal(FiniteThreshold),
    Entity(EntityId),
}

/// At least one strict threshold is required to evaluate a numeric state condition.
#[derive(Debug, Clone)]
pub enum NumericStateBounds {
    Above(NumericStateThreshold),
    Below(NumericStateThreshold),
    Between {
        above: NumericStateThreshold,
        below: NumericStateThreshold,
    },
}

#[derive(Serialize, Deserialize)]
struct NumericStateBoundFields<T> {
    #[serde(skip_serializing_if = "Option::is_none")]
    above: Option<T>,
    #[serde(skip_serializing_if = "Option::is_none")]
    below: Option<T>,
}

impl NumericStateBounds {
    pub(crate) fn from_fields(
        above: Option<NumericStateThreshold>,
        below: Option<NumericStateThreshold>,
    ) -> Result<Self, &'static str> {
        match (above, below) {
            (Some(above), Some(below)) => Ok(Self::Between { above, below }),
            (Some(above), None) => Ok(Self::Above(above)),
            (None, Some(below)) => Ok(Self::Below(below)),
            (None, None) => Err("at least one of ['below', 'above'] is required"),
        }
    }

    pub(crate) fn fields(
        &self,
    ) -> (
        Option<&NumericStateThreshold>,
        Option<&NumericStateThreshold>,
    ) {
        match self {
            Self::Above(above) => (Some(above), None),
            Self::Below(below) => (None, Some(below)),
            Self::Between { above, below } => (Some(above), Some(below)),
        }
    }
}

impl Serialize for NumericStateBounds {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let (above, below) = self.fields();
        NumericStateBoundFields { above, below }.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for NumericStateBounds {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let NumericStateBoundFields { above, below } = Deserialize::deserialize(deserializer)?;
        Self::from_fields(above, below).map_err(serde::de::Error::custom)
    }
}

/// Numeric state condition - check numeric thresholds
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NumericStateCondition {
    /// Entity IDs to check
    pub entity_id: EntityIdSpec,

    /// Attribute to check (uses state if not set)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attribute: Option<String>,

    /// Required bounds, serialized as the existing flat `above` and `below` keys.
    #[serde(flatten)]
    pub bounds: NumericStateBounds,

    /// Template to extract value
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_template: Option<String>,
}

/// Time condition - check current time
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeCondition {
    /// Must be after this time
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<TimeSpec>,

    /// Must be before this time
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<TimeSpec>,

    /// A missing filter allows any day; a present empty filter matches no day.
    #[serde(
        default,
        deserialize_with = "deserialize_weekday_selection",
        skip_serializing_if = "Option::is_none"
    )]
    pub weekday: Option<Vec<WeekdaySpec>>,
}

fn deserialize_weekday_selection<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<WeekdaySpec>>, D::Error> {
    deserialize_weekdays(deserializer).map(Some)
}

fn deserialize_weekdays<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<WeekdaySpec>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Selection {
        Single(WeekdaySpec),
        List(Vec<WeekdaySpec>),
    }

    Ok(match Option::<Selection>::deserialize(deserializer)? {
        Some(Selection::Single(day)) => vec![day],
        Some(Selection::List(days)) => days,
        None => Vec::new(),
    })
}

/// Sun condition - check sun position
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "SunConfig", into = "SunConfig")]
pub struct SunCondition {
    bounds: SunBounds,

    /// Offset after the after position (seconds, can be negative)
    pub after_offset: Option<i64>,

    /// Offset before the before position (seconds, can be negative)
    pub before_offset: Option<i64>,
}

#[derive(Debug, Clone, Copy)]
enum SunBounds {
    After(SunPosition),
    Before(SunPosition),
    Between {
        after: SunPosition,
        before: SunPosition,
    },
}

impl SunCondition {
    pub(crate) fn bounds(&self) -> (Option<SunPosition>, Option<SunPosition>) {
        match self.bounds {
            SunBounds::After(after) => (Some(after), None),
            SunBounds::Before(before) => (None, Some(before)),
            SunBounds::Between { after, before } => (Some(after), Some(before)),
        }
    }
}

#[derive(Serialize, Deserialize)]
struct SunConfig {
    #[serde(
        default,
        deserialize_with = "deserialize_sun_position",
        skip_serializing_if = "Option::is_none"
    )]
    after: Option<SunPosition>,

    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        with = "crate::trigger::option_signed_duration_serde"
    )]
    after_offset: Option<i64>,

    #[serde(
        default,
        deserialize_with = "deserialize_sun_position",
        skip_serializing_if = "Option::is_none"
    )]
    before: Option<SunPosition>,

    #[serde(
        skip_serializing_if = "Option::is_none",
        default,
        with = "crate::trigger::option_signed_duration_serde"
    )]
    before_offset: Option<i64>,
}

fn deserialize_sun_position<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<SunPosition>, D::Error> {
    SunPosition::deserialize(deserializer).map(Some)
}

impl TryFrom<SunConfig> for SunCondition {
    type Error = &'static str;

    fn try_from(value: SunConfig) -> Result<Self, Self::Error> {
        let bounds = match (value.after, value.before) {
            (Some(after), Some(before)) => SunBounds::Between { after, before },
            (Some(after), None) => SunBounds::After(after),
            (None, Some(before)) => SunBounds::Before(before),
            (None, None) => return Err("at least one of ['before', 'after'] is required"),
        };
        Ok(Self {
            bounds,
            after_offset: value.after_offset,
            before_offset: value.before_offset,
        })
    }
}

impl From<SunCondition> for SunConfig {
    fn from(condition: SunCondition) -> Self {
        let (after, before) = condition.bounds();
        Self {
            after,
            after_offset: condition.after_offset,
            before,
            before_offset: condition.before_offset,
        }
    }
}

/// Zone condition - check entity location
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZoneCondition {
    /// Entity to check (person or device_tracker)
    pub entity_id: EntityIdSpec,

    /// Zone entity
    pub zone: String,
}

/// Template condition - evaluate template
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TemplateCondition {
    /// Template that must evaluate to true
    pub value_template: String,
}

/// Trigger condition - check which trigger fired
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriggerCondition {
    /// Trigger ID to match
    pub id: String,
}

/// AND condition - all must be true
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndCondition {
    /// Conditions to evaluate
    pub conditions: Vec<Condition>,
}

/// OR condition - any must be true
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OrCondition {
    /// Conditions to evaluate
    pub conditions: Vec<Condition>,
}

/// NOT condition - must be false
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NotCondition {
    /// Condition to negate
    #[serde(
        rename = "conditions",
        serialize_with = "serialize_negated",
        deserialize_with = "deserialize_negated"
    )]
    pub condition: Box<Condition>,
}

fn serialize_negated<S: Serializer>(
    condition: &Condition,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    [condition].serialize(serializer)
}

fn deserialize_negated<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Box<Condition>, D::Error> {
    let [condition] = <[Box<Condition>; 1]>::deserialize(deserializer)?;
    Ok(condition)
}

/// Device condition - integration-specific
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceCondition {
    /// Device ID
    pub device_id: String,

    /// Integration domain
    pub domain: String,

    /// Integration-owned options, including its condition type if supplied.
    #[serde(flatten)]
    pub data: serde_json::Map<String, serde_json::Value>,
}

// --- Supporting types ---

/// Time specification for conditions
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TimeSpec {
    /// Fixed time (HH:MM:SS)
    Fixed(NaiveTime),
    /// Entity ID (input_datetime)
    Entity(String),
}

/// Weekday specification
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WeekdaySpec {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl From<WeekdaySpec> for Weekday {
    fn from(w: WeekdaySpec) -> Self {
        match w {
            WeekdaySpec::Mon => Weekday::Mon,
            WeekdaySpec::Tue => Weekday::Tue,
            WeekdaySpec::Wed => Weekday::Wed,
            WeekdaySpec::Thu => Weekday::Thu,
            WeekdaySpec::Fri => Weekday::Fri,
            WeekdaySpec::Sat => Weekday::Sat,
            WeekdaySpec::Sun => Weekday::Sun,
        }
    }
}

/// Sun position
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SunPosition {
    Sunrise,
    Sunset,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_state_condition_deserialize() {
        let json = r#"{
            "condition": "state",
            "entity_id": "light.living_room",
            "state": "on"
        }"#;

        let condition: Condition = serde_json::from_str(json).unwrap();
        assert!(matches!(condition, Condition::State(_)));
    }

    #[test]
    fn test_numeric_state_condition() {
        let json = r#"{
            "condition": "numeric_state",
            "entity_id": "sensor.temperature",
            "above": 70,
            "below": 80
        }"#;

        let condition: Condition = serde_json::from_str(json).unwrap();
        assert!(matches!(
            condition,
            Condition::NumericState(NumericStateCondition {
                bounds: NumericStateBounds::Between {
                    above: NumericStateThreshold::Literal(FiniteThreshold(70.0)),
                    below: NumericStateThreshold::Literal(FiniteThreshold(80.0)),
                },
                ..
            })
        ));
    }

    #[test]
    fn test_time_condition() {
        let json = r#"{
            "condition": "time",
            "after": "08:00:00",
            "before": "20:00:00",
            "weekday": ["mon", "tue", "wed"]
        }"#;

        let condition: Condition = serde_json::from_str(json).unwrap();
        if let Condition::Time(c) = condition {
            assert_eq!(c.weekday.as_ref().map(Vec::len), Some(3));
        } else {
            panic!("Expected Time condition");
        }
    }

    #[test]
    fn test_and_condition() {
        let json = r#"{
            "condition": "and",
            "conditions": [
                {"condition": "state", "entity_id": "light.one", "state": "on"},
                {"condition": "state", "entity_id": "light.two", "state": "on"}
            ]
        }"#;

        let condition: Condition = serde_json::from_str(json).unwrap();
        if let Condition::And(c) = condition {
            assert_eq!(c.conditions.len(), 2);
        } else {
            panic!("Expected And condition");
        }
    }

    #[test]
    fn test_template_condition() {
        let json = r#"{
            "condition": "template",
            "value_template": "{{ is_state('light.test', 'on') }}"
        }"#;

        let condition: Condition = serde_json::from_str(json).unwrap();
        if let Condition::Template(c) = condition {
            assert!(c.value_template.contains("is_state"));
        } else {
            panic!("Expected Template condition");
        }
    }

    #[test]
    fn test_trigger_condition() {
        let json = r#"{
            "condition": "trigger",
            "id": "motion_detected"
        }"#;

        let condition: Condition = serde_json::from_str(json).unwrap();
        if let Condition::Trigger(c) = condition {
            assert_eq!(c.id, "motion_detected");
        } else {
            panic!("Expected Trigger condition");
        }
    }

    #[test]
    fn test_condition_helpers() {
        let c1 = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("light.test".to_string()),
            state: StateMatch::Single("on".to_string()),
            attribute: None,
            r#for: None,
            match_regex: false,
        });

        let c2 = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("light.test2".to_string()),
            state: StateMatch::Single("on".to_string()),
            attribute: None,
            r#for: None,
            match_regex: false,
        });

        // Test AND helper
        let and = Condition::and(vec![c1.clone(), c2.clone()]);
        assert!(matches!(and, Condition::And(_)));

        // Test OR helper
        let or = Condition::or(vec![c1.clone(), c2.clone()]);
        assert!(matches!(or, Condition::Or(_)));

        // Test NOT helper
        let not = Condition::not(c1);
        assert!(matches!(not, Condition::Not(_)));
    }
}
