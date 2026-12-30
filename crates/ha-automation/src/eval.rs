//! Condition evaluation logic
//!
//! This module provides the runtime evaluation of conditions against the current
//! state of the system. Conditions are evaluated at trigger time to determine
//! whether automation actions should execute.

use chrono::{DateTime, Datelike, Local, NaiveTime};
use ha_state_store::StateStore;
use ha_template::{TemplateEngine, TemplateResult};
use regex::Regex;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::ops::Bound::{self, Excluded, Included, Unbounded};
use std::ops::RangeBounds;
use std::sync::Arc;
use tracing::{debug, trace};

use crate::condition::{
    AndCondition, Condition, ConditionError, ConditionResult, DeviceCondition, NotCondition,
    NumericStateBounds, NumericStateCondition, NumericStateThreshold, OrCondition, StateCondition,
    SunCondition, SunPosition, TimeCondition, TimeSpec, TriggerCondition, ZoneCondition,
};
use crate::trigger::{StateMatch, TriggerData};

/// Context for condition evaluation
///
/// Contains all the runtime data needed to evaluate conditions, including
/// trigger information, variables, and time override for testing.
#[derive(Debug, Clone, Default)]
pub struct EvalContext {
    /// The trigger that fired (if any)
    pub trigger: Option<TriggerData>,

    /// Additional variables available in templates
    pub variables: HashMap<String, serde_json::Value>,

    /// Override for current time (for testing)
    pub time_override: Option<chrono::DateTime<Local>>,
}

impl EvalContext {
    /// Create a new empty evaluation context
    pub fn new() -> Self {
        Self::default()
    }

    /// Create context with trigger data
    pub fn with_trigger(trigger: TriggerData) -> Self {
        Self {
            trigger: Some(trigger),
            ..Default::default()
        }
    }

    /// Add a variable to the context
    pub fn with_var(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.variables.insert(key.into(), value);
        self
    }

    /// Set time override for testing
    pub fn with_time(mut self, time: chrono::DateTime<Local>) -> Self {
        self.time_override = Some(time);
        self
    }

    /// Get current time (or override if set)
    pub fn now(&self) -> chrono::DateTime<Local> {
        self.time_override.unwrap_or_else(Local::now)
    }

    /// Convert context to template variables
    pub fn to_template_context(&self) -> serde_json::Value {
        let mut ctx = serde_json::Map::new();

        // Add trigger data if present
        if let Some(trigger) = &self.trigger {
            ctx.insert(
                "trigger".to_string(),
                serde_json::to_value(trigger).unwrap_or(serde_json::Value::Null),
            );
        }

        // Add all variables
        for (k, v) in &self.variables {
            ctx.insert(k.clone(), v.clone());
        }

        serde_json::Value::Object(ctx)
    }
}

struct Evaluation<'a> {
    context: &'a EvalContext,
    clock: OnceCell<DateTime<Local>>,
}

impl<'a> Evaluation<'a> {
    fn new(context: &'a EvalContext) -> Self {
        Self {
            context,
            clock: OnceCell::new(),
        }
    }

    fn now(&self) -> DateTime<Local> {
        *self.clock.get_or_init(|| self.context.now())
    }
}

/// Condition evaluator
///
/// Evaluates conditions against the current system state using the state machine
/// and template engine for state access and template rendering.
pub struct ConditionEvaluator {
    state_machine: Arc<StateStore>,
    template_engine: Arc<TemplateEngine>,
}

impl ConditionEvaluator {
    /// Create a new condition evaluator
    pub fn new(state_machine: Arc<StateStore>, template_engine: Arc<TemplateEngine>) -> Self {
        Self {
            state_machine,
            template_engine,
        }
    }

    /// Evaluate a condition
    ///
    /// Returns `true` if the condition is satisfied, `false` otherwise.
    pub fn evaluate(&self, condition: &Condition, ctx: &EvalContext) -> ConditionResult<bool> {
        self.evaluate_in(condition, &Evaluation::new(ctx))
    }

    fn evaluate_in(
        &self,
        condition: &Condition,
        evaluation: &Evaluation<'_>,
    ) -> ConditionResult<bool> {
        let ctx = evaluation.context;
        match condition {
            Condition::And(c) => self.eval_and(c, evaluation),
            Condition::Device(c) => self.eval_device(c, ctx),
            Condition::Not(c) => self.eval_not(c, evaluation),
            Condition::NumericState(c) => self.eval_numeric_state(c, ctx),
            Condition::Or(c) => self.eval_or(c, evaluation),
            Condition::State(c) => self.eval_state(c, ctx),
            Condition::Sun(c) => self.eval_sun(c, evaluation.now()),
            Condition::Template(c) => self
                .evaluate_template(&c.value_template, ctx)
                .map_err(|e| ConditionError::Template(e.to_string())),
            Condition::Time(c) => self.eval_time(c, evaluation.now()),
            Condition::Trigger(c) => self.eval_trigger(c, ctx),
            Condition::Zone(c) => self.eval_zone(c, ctx),
        }
    }

    /// Render a template condition. Only the text `true` matches, ignoring case
    /// and surrounding whitespace.
    pub fn evaluate_template(&self, source: &str, ctx: &EvalContext) -> TemplateResult<bool> {
        let rendered = self
            .template_engine
            .render_with_context(source, ctx.to_template_context())?;

        // Home Assistant strips the rendered text using Python's whitespace set.
        Ok(rendered
            .trim_matches(|ch: char| ch.is_whitespace() || matches!(ch, '\u{001c}'..='\u{001f}'))
            .eq_ignore_ascii_case("true"))
    }

    /// Evaluate multiple conditions (all must pass)
    pub fn evaluate_all(
        &self,
        conditions: &[Condition],
        ctx: &EvalContext,
    ) -> ConditionResult<bool> {
        self.evaluate_all_in(conditions, &Evaluation::new(ctx))
    }

    fn evaluate_all_in(
        &self,
        conditions: &[Condition],
        evaluation: &Evaluation<'_>,
    ) -> ConditionResult<bool> {
        for condition in conditions {
            if !self.evaluate_in(condition, evaluation)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Evaluate multiple conditions (any must pass)
    pub fn evaluate_any(
        &self,
        conditions: &[Condition],
        ctx: &EvalContext,
    ) -> ConditionResult<bool> {
        self.evaluate_any_in(conditions, &Evaluation::new(ctx))
    }

    fn evaluate_any_in(
        &self,
        conditions: &[Condition],
        evaluation: &Evaluation<'_>,
    ) -> ConditionResult<bool> {
        for condition in conditions {
            if self.evaluate_in(condition, evaluation)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    // --- Individual condition evaluators ---

    fn eval_state(&self, condition: &StateCondition, _ctx: &EvalContext) -> ConditionResult<bool> {
        if condition.r#for.is_some() {
            return Err(ConditionError::UnsupportedStateDuration);
        }
        let entity_ids = condition.entity_id.ids();
        debug!("Evaluating state condition");

        for entity_id in entity_ids {
            let value = if let Some(attr) = &condition.attribute {
                // Check attribute value
                self.get_attribute_value(entity_id, attr)?
            } else {
                // Check state value
                self.state_machine
                    .get_state(entity_id)
                    .ok_or_else(|| ConditionError::EntityNotFound(entity_id.to_string()))?
            };

            let matches = if condition.match_regex {
                self.matches_regex(&value, &condition.state)?
            } else {
                condition.state.matches(&value)
            };

            trace!(matches, "State check result");

            if !matches {
                return Ok(false);
            }

            // TODO(plan:T-04): Handle 'for' duration check
            // This would require tracking when the entity entered this state
        }

        Ok(true)
    }

    fn eval_numeric_state(
        &self,
        condition: &NumericStateCondition,
        ctx: &EvalContext,
    ) -> ConditionResult<bool> {
        let entity_ids = condition.entity_id.ids();
        debug!("Evaluating numeric state condition");

        for entity_id in entity_ids {
            // Get the value to check
            let value_str = if let Some(attr) = &condition.attribute {
                self.get_attribute_value(entity_id, attr)?
            } else if let Some(value_template) = &condition.value_template {
                // Evaluate template to get value
                let template_ctx = ctx.to_template_context();
                self.template_engine
                    .render_with_context(value_template, &template_ctx)
                    .map_err(|e| ConditionError::Template(e.to_string()))?
            } else {
                self.state_machine
                    .get_state(entity_id)
                    .ok_or_else(|| ConditionError::EntityNotFound(entity_id.to_string()))?
            };

            // Parse as number
            let value: f64 = value_str.parse().map_err(|_| {
                ConditionError::InvalidState(format!("'{}' is not a number", value_str))
            })?;

            let outside_bounds = match &condition.bounds {
                NumericStateBounds::Above(above) => {
                    value <= self.resolve_numeric_threshold(above)?
                }
                NumericStateBounds::Below(below) => {
                    value >= self.resolve_numeric_threshold(below)?
                }
                NumericStateBounds::Between { above, below } => {
                    value <= self.resolve_numeric_threshold(above)?
                        || value >= self.resolve_numeric_threshold(below)?
                }
            };
            if outside_bounds {
                trace!("Numeric state bound not satisfied");
                return Ok(false);
            }

            trace!("Numeric state check passed");
        }

        Ok(true)
    }

    fn eval_time(&self, condition: &TimeCondition, now: DateTime<Local>) -> ConditionResult<bool> {
        debug!("Evaluating time condition");

        let after = condition
            .after
            .as_ref()
            .map(|bound| self.resolve_time_spec(bound))
            .transpose()?
            .unwrap_or(NaiveTime::MIN);
        let before = condition
            .before
            .as_ref()
            .map(|bound| self.resolve_time_spec(bound))
            .transpose()?
            .unwrap_or_else(|| NaiveTime::from_hms_micro_opt(23, 59, 59, 999_999).unwrap());

        // An overnight range is either side of midnight. Equal endpoints
        // cover the whole day because the start includes their shared instant.
        if !in_cyclic_range(
            now.time(),
            Included(after),
            Excluded(before),
            after >= before,
        ) {
            return Ok(false);
        }
        if condition.weekday.as_ref().is_some_and(|days| {
            !days
                .iter()
                .any(|day| chrono::Weekday::from(*day) == now.weekday())
        }) {
            trace!("Weekday doesn't match");
            return Ok(false);
        }

        Ok(true)
    }

    fn eval_sun(&self, condition: &SunCondition, now: DateTime<Local>) -> ConditionResult<bool> {
        // For sun conditions, we need sun.sun entity state
        // In HA, this is provided by the sun integration
        debug!("Evaluating sun condition");

        let sun_state = self.state_machine.get("sun.sun");

        let Some(sun) = sun_state else {
            // If no sun entity exists, we can't evaluate
            return Err(ConditionError::EntityNotFound("sun.sun".to_string()));
        };

        // Get next sunrise/sunset times from sun entity attributes
        let get_sun_time = |event: SunPosition| -> ConditionResult<DateTime<Local>> {
            let attr_name = match event {
                SunPosition::Sunrise => "next_rising",
                SunPosition::Sunset => "next_setting",
            };

            let time_str = sun
                .attributes
                .get(attr_name)
                .and_then(|v| v.as_str())
                .ok_or_else(|| {
                    ConditionError::InvalidState(format!("sun.sun missing {} attribute", attr_name))
                })?;

            DateTime::parse_from_rfc3339(time_str)
                .map(|time| time.with_timezone(&Local))
                .map_err(|e| ConditionError::InvalidState(format!("Invalid sun time: {}", e)))
        };

        let (after, before) = condition.bounds();
        let overnight = matches!(
            (after, before),
            (Some(SunPosition::Sunset), Some(SunPosition::Sunrise))
        );
        let after = after.map(get_sun_time).transpose()?;
        let before = before.map(get_sun_time).transpose()?;
        // Next-event timestamps can already describe one continuous night,
        // from today's sunset to tomorrow's sunrise. Only use the two arms
        // of a wrapped range when the reported sunset comes after sunrise.
        let wraps = overnight && after.zip(before).is_some_and(|(a, b)| a >= b);
        let endpoint = |time: Option<DateTime<Local>>, offset: Option<i64>| {
            let Some(time) = time else {
                return Ok(Unbounded);
            };
            let shifted = chrono::Duration::try_seconds(offset.unwrap_or(0))
                .and_then(|offset| time.checked_add_signed(offset))
                .ok_or_else(|| ConditionError::InvalidConfig("sun offset out of range".into()))?;
            Ok(if overnight {
                Excluded(shifted)
            } else {
                Included(shifted)
            })
        };
        Ok(in_cyclic_range(
            now,
            endpoint(after, condition.after_offset)?,
            endpoint(before, condition.before_offset)?,
            wraps,
        ))
    }

    fn eval_zone(&self, condition: &ZoneCondition, _ctx: &EvalContext) -> ConditionResult<bool> {
        let entity_ids = condition.entity_id.ids();
        debug!("Evaluating zone condition");

        for entity_id in entity_ids {
            let state = self
                .state_machine
                .get(entity_id)
                .ok_or_else(|| ConditionError::EntityNotFound(entity_id.to_string()))?;

            // The state of a device_tracker/person is the zone name
            // e.g., "home", "work", or "not_home"
            let zone_name = if condition.zone.starts_with("zone.") {
                // Extract zone name from entity_id
                condition
                    .zone
                    .strip_prefix("zone.")
                    .unwrap_or(&condition.zone)
            } else {
                &condition.zone
            };

            if state.state != zone_name {
                trace!("Zone doesn't match");
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn eval_trigger(
        &self,
        condition: &TriggerCondition,
        ctx: &EvalContext,
    ) -> ConditionResult<bool> {
        debug!("Evaluating trigger condition");

        let matches = ctx
            .trigger
            .as_ref()
            .and_then(|t| t.id.as_ref())
            .map(|id| id == &condition.id)
            .unwrap_or(false);

        trace!(matches, "Trigger ID check result");
        Ok(matches)
    }

    fn eval_and(
        &self,
        condition: &AndCondition,
        evaluation: &Evaluation<'_>,
    ) -> ConditionResult<bool> {
        debug!(
            count = condition.conditions.len(),
            "Evaluating AND condition"
        );
        self.evaluate_all_in(&condition.conditions, evaluation)
    }

    fn eval_or(
        &self,
        condition: &OrCondition,
        evaluation: &Evaluation<'_>,
    ) -> ConditionResult<bool> {
        debug!(
            count = condition.conditions.len(),
            "Evaluating OR condition"
        );
        self.evaluate_any_in(&condition.conditions, evaluation)
    }

    fn eval_not(
        &self,
        condition: &NotCondition,
        evaluation: &Evaluation<'_>,
    ) -> ConditionResult<bool> {
        debug!("Evaluating NOT condition");
        let inner_result = self.evaluate_in(&condition.condition, evaluation)?;
        Ok(!inner_result)
    }

    fn eval_device(
        &self,
        condition: &DeviceCondition,
        _ctx: &EvalContext,
    ) -> ConditionResult<bool> {
        Err(ConditionError::UnsupportedDevice(condition.domain.clone()))
    }

    // --- Helper methods ---

    fn get_attribute_value(&self, entity_id: &str, attribute: &str) -> ConditionResult<String> {
        let state = self
            .state_machine
            .get(entity_id)
            .ok_or_else(|| ConditionError::EntityNotFound(entity_id.to_string()))?;

        let value = state
            .attributes
            .get(attribute)
            .ok_or_else(|| {
                ConditionError::InvalidState(format!(
                    "Entity {} missing attribute {}",
                    entity_id, attribute
                ))
            })?
            .clone();

        // Convert JSON value to string
        Ok(json_value_to_string(&value))
    }

    fn resolve_numeric_threshold(&self, threshold: &NumericStateThreshold) -> ConditionResult<f64> {
        match threshold {
            NumericStateThreshold::Entity(entity_id) => {
                let entity_id = entity_id.to_string();
                let state_str = self
                    .state_machine
                    .get_state(&entity_id)
                    .ok_or(ConditionError::EntityNotFound(entity_id))?;

                state_str.parse().map_err(|_| {
                    ConditionError::InvalidState(format!("'{}' is not a number", state_str))
                })
            }
            NumericStateThreshold::Literal(n) => Ok((*n).into()),
        }
    }

    fn resolve_time_spec(&self, spec: &TimeSpec) -> ConditionResult<NaiveTime> {
        match spec {
            TimeSpec::Entity(entity_id) => {
                let state_str = self
                    .state_machine
                    .get_state(entity_id)
                    .ok_or_else(|| ConditionError::EntityNotFound(entity_id.clone()))?;

                // Parse time from entity state (format: HH:MM:SS or HH:MM)
                parse_time(&state_str).ok_or_else(|| {
                    ConditionError::InvalidState(format!("'{}' is not a valid time", state_str))
                })
            }
            TimeSpec::Fixed(time) => Ok(*time),
        }
    }

    fn matches_regex(&self, value: &str, pattern: &StateMatch) -> ConditionResult<bool> {
        let patterns = match pattern {
            StateMatch::Single(p) => vec![p.as_str()],
            StateMatch::List(ps) => ps.iter().map(|s| s.as_str()).collect(),
        };

        for pattern in patterns {
            let re = Regex::new(pattern)
                .map_err(|e| ConditionError::InvalidConfig(format!("Invalid regex: {}", e)))?;

            if re.is_match(value) {
                return Ok(true);
            }
        }

        Ok(false)
    }
}

// --- Utility functions ---

fn in_cyclic_range<T: Ord>(value: T, start: Bound<T>, end: Bound<T>, wraps: bool) -> bool {
    if wraps {
        (start, Unbounded).contains(&value) || (Unbounded, end).contains(&value)
    } else {
        (start, end).contains(&value)
    }
}

/// Convert JSON value to string for comparison
fn json_value_to_string(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::Null => "null".to_string(),
        _ => value.to_string(),
    }
}

/// Parse time string in various formats
fn parse_time(s: &str) -> Option<NaiveTime> {
    // Try HH:MM:SS
    if let Ok(t) = NaiveTime::parse_from_str(s, "%H:%M:%S") {
        return Some(t);
    }

    // Try HH:MM
    if let Ok(t) = NaiveTime::parse_from_str(s, "%H:%M") {
        return Some(t);
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::condition::{TemplateCondition, WeekdaySpec};
    use crate::trigger::EntityIdSpec;
    use chrono::TimeZone;
    use ha_core::{Context, EntityId};
    use ha_event_bus::EventBus;

    fn make_test_evaluator() -> (ConditionEvaluator, Arc<StateStore>) {
        let event_bus = Arc::new(EventBus::new());
        let state_machine = Arc::new(StateStore::new(event_bus));
        let template_engine = Arc::new(TemplateEngine::new(state_machine.clone()));
        let evaluator = ConditionEvaluator::new(state_machine.clone(), template_engine);
        (evaluator, state_machine)
    }

    fn set_state(
        sm: &StateStore,
        entity_id: &str,
        state: &str,
        attrs: HashMap<String, serde_json::Value>,
    ) {
        let (domain, object_id) = entity_id.split_once('.').unwrap();
        let eid = EntityId::new(domain, object_id).unwrap();
        sm.set(eid, state, attrs, Context::new());
    }

    #[test]
    fn test_state_condition_simple() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "light.living_room", "on", HashMap::new());

        let condition = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("light.living_room".to_string()),
            state: StateMatch::Single("on".to_string()),
            attribute: None,
            r#for: None,
            match_regex: false,
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn direct_evaluation_rejects_a_state_duration_it_cannot_enforce() {
        let (evaluator, states) = make_test_evaluator();
        set_state(&states, "light.a", "on", HashMap::new());
        let context = EvalContext::new();
        let plain = serde_json::json!({"condition":"state","entity_id":"light.a","state":"on"});
        let immediate: Condition = serde_json::from_value(plain.clone()).unwrap();
        assert!(evaluator.evaluate(&immediate, &context).unwrap());

        // The legacy evaluator wrapper decodes this same executable type directly.
        let mut timed = plain;
        timed["for"] = serde_json::json!("00:00:01");
        let timed: Condition = serde_json::from_value(timed).unwrap();
        assert!(matches!(&timed, Condition::State(state) if state.r#for.is_some()));
        let result = evaluator.evaluate(&timed, &context);
        assert!(
            matches!(&result, Err(error) if error.to_string().contains("state duration")),
            "matched state with an unenforced duration: {result:?}"
        );
    }

    #[test]
    fn test_state_condition_multiple_states() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "person.john", "home", HashMap::new());

        let condition = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("person.john".to_string()),
            state: StateMatch::List(vec!["home".to_string(), "work".to_string()]),
            attribute: None,
            r#for: None,
            match_regex: false,
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_state_condition_attribute() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(
            &sm,
            "light.living_room",
            "on",
            HashMap::from([("brightness".to_string(), serde_json::json!(255))]),
        );

        let condition = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("light.living_room".to_string()),
            state: StateMatch::Single("255".to_string()),
            attribute: Some("brightness".to_string()),
            r#for: None,
            match_regex: false,
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_state_condition_regex() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "sensor.status", "running_fast", HashMap::new());

        let condition = Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("sensor.status".to_string()),
            state: StateMatch::Single("running.*".to_string()),
            attribute: None,
            r#for: None,
            match_regex: true,
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_numeric_state_condition() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "sensor.temperature", "75", HashMap::new());

        let condition = Condition::NumericState(NumericStateCondition {
            entity_id: EntityIdSpec::Single("sensor.temperature".to_string()),
            attribute: None,
            bounds: NumericStateBounds::Between {
                above: NumericStateThreshold::Literal(70.0.try_into().unwrap()),
                below: NumericStateThreshold::Literal(80.0.try_into().unwrap()),
            },
            value_template: None,
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // Value outside range
        set_state(&sm, "sensor.temperature", "85", HashMap::new());
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_time_condition() {
        let (evaluator, _sm) = make_test_evaluator();

        let condition = Condition::Time(TimeCondition {
            after: Some(TimeSpec::Fixed(NaiveTime::from_hms_opt(0, 0, 0).unwrap())),
            before: Some(TimeSpec::Fixed(
                NaiveTime::from_hms_opt(23, 59, 59).unwrap(),
            )),
            weekday: None,
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_time_condition_weekday() {
        let (evaluator, _sm) = make_test_evaluator();

        // Create a condition that only allows Monday
        let condition = Condition::Time(TimeCondition {
            after: None,
            before: None,
            weekday: Some(vec![WeekdaySpec::Mon]),
        });

        // Test with a known Monday
        let monday = chrono::Local
            .with_ymd_and_hms(2024, 1, 1, 12, 0, 0)
            .unwrap();
        let ctx = EvalContext::new().with_time(monday);
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // Test with a known Tuesday
        let tuesday = chrono::Local
            .with_ymd_and_hms(2024, 1, 2, 12, 0, 0)
            .unwrap();
        let ctx = EvalContext::new().with_time(tuesday);
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_template_condition() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "light.test", "on", HashMap::new());

        let condition = Condition::Template(TemplateCondition {
            value_template: "{{ is_state('light.test', 'on') }}".to_string(),
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_trigger_condition() {
        let (evaluator, _sm) = make_test_evaluator();

        let condition = Condition::Trigger(TriggerCondition {
            id: "motion_detected".to_string(),
        });

        // Without trigger data
        let ctx = EvalContext::new();
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());

        // With matching trigger
        let trigger = TriggerData::new("state").with_id("motion_detected");
        let ctx = EvalContext::with_trigger(trigger);
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // With non-matching trigger
        let trigger = TriggerData::new("state").with_id("other_trigger");
        let ctx = EvalContext::with_trigger(trigger);
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_and_condition() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "light.one", "on", HashMap::new());
        set_state(&sm, "light.two", "on", HashMap::new());

        let condition = Condition::and(vec![
            Condition::State(StateCondition {
                entity_id: EntityIdSpec::Single("light.one".to_string()),
                state: StateMatch::Single("on".to_string()),
                attribute: None,
                r#for: None,
                match_regex: false,
            }),
            Condition::State(StateCondition {
                entity_id: EntityIdSpec::Single("light.two".to_string()),
                state: StateMatch::Single("on".to_string()),
                attribute: None,
                r#for: None,
                match_regex: false,
            }),
        ]);

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // Turn one light off
        set_state(&sm, "light.two", "off", HashMap::new());
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_or_condition() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "light.one", "off", HashMap::new());
        set_state(&sm, "light.two", "on", HashMap::new());

        let condition = Condition::or(vec![
            Condition::State(StateCondition {
                entity_id: EntityIdSpec::Single("light.one".to_string()),
                state: StateMatch::Single("on".to_string()),
                attribute: None,
                r#for: None,
                match_regex: false,
            }),
            Condition::State(StateCondition {
                entity_id: EntityIdSpec::Single("light.two".to_string()),
                state: StateMatch::Single("on".to_string()),
                attribute: None,
                r#for: None,
                match_regex: false,
            }),
        ]);

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // Turn both lights off
        set_state(&sm, "light.two", "off", HashMap::new());
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_not_condition() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "light.test", "off", HashMap::new());

        let condition = Condition::not(Condition::State(StateCondition {
            entity_id: EntityIdSpec::Single("light.test".to_string()),
            state: StateMatch::Single("on".to_string()),
            attribute: None,
            r#for: None,
            match_regex: false,
        }));

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // Turn light on
        set_state(&sm, "light.test", "on", HashMap::new());
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_zone_condition() {
        let (evaluator, sm) = make_test_evaluator();
        set_state(&sm, "person.john", "home", HashMap::new());

        let condition = Condition::Zone(ZoneCondition {
            entity_id: EntityIdSpec::Single("person.john".to_string()),
            zone: "home".to_string(),
        });

        let ctx = EvalContext::new();
        assert!(evaluator.evaluate(&condition, &ctx).unwrap());

        // Change location
        set_state(&sm, "person.john", "work", HashMap::new());
        assert!(!evaluator.evaluate(&condition, &ctx).unwrap());
    }

    #[test]
    fn test_eval_context() {
        let trigger = TriggerData::new("state")
            .with_id("test_trigger")
            .with_var("entity_id", serde_json::json!("light.test"));

        let ctx = EvalContext::with_trigger(trigger).with_var("custom_var", serde_json::json!(42));

        let template_ctx = ctx.to_template_context();
        assert!(template_ctx.get("trigger").is_some());
        assert!(template_ctx.get("custom_var").is_some());
    }
}
