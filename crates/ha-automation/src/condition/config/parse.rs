use super::model::{
    entity_spec, Bounds, Checked, CheckedNumericState, CheckedState, Enabled, Kind, Logic,
    MatchMode, Options, StateTiming, Threshold,
};
use super::period;
use super::{ConfigError, Issue, IssueCode, PathPart};
use crate::condition::{Condition, DeviceCondition, StateCondition, TimeCondition, TimeSpec};
use crate::trigger::StateMatch;
use chrono::NaiveTime;
use ha_core::EntityId;
use regex::Regex;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::sync::OnceLock;

const CONDITION: &str = "condition";
const CONDITIONS: &str = "conditions";
const OPTIONS: [&str; 3] = ["alias", "enabled", "note"];

pub(super) struct Parser {
    pub(super) errors: Vec<Issue>,
    pub(super) unsupported: Option<ConfigError>,
    execution: bool,
    template_parser: minijinja::Environment<'static>,
}

fn key(path: &[PathPart], name: &str) -> Vec<PathPart> {
    let mut path = path.to_vec();
    path.push(PathPart::Key(name.into()));
    path
}

impl Parser {
    pub(super) fn new(execution: bool) -> Self {
        Self {
            errors: Vec::new(),
            unsupported: None,
            execution,
            template_parser: minijinja::Environment::new(),
        }
    }

    fn issue(&mut self, path: &[PathPart], message: impl Into<String>, code: Option<IssueCode>) {
        self.errors.push(Issue {
            path: path.to_vec(),
            message: message.into(),
            code,
        });
    }

    fn unsupported(&mut self, path: &[PathPart], feature: impl Into<String>) {
        if self.unsupported.is_none() {
            self.unsupported = Some(ConfigError::Unsupported {
                path: path.to_vec(),
                feature: feature.into(),
            });
        }
    }

    fn required<'a>(
        &mut self,
        map: &'a Map<String, Value>,
        name: &str,
        path: &[PathPart],
    ) -> Option<&'a Value> {
        map.get(name).or_else(|| {
            self.issue(
                &key(path, name),
                "required key not provided",
                Some(IssueCode::Required),
            );
            None
        })
    }

    fn extras(
        &mut self,
        map: &Map<String, Value>,
        fields: &[&str],
        path: &[PathPart],
        state: bool,
    ) {
        for (name, value) in map {
            if (name == "note" && !value.is_string())
                || (!fields.contains(&name.as_str()) && !OPTIONS.contains(&name.as_str()))
            {
                let message = if state && name == "or" {
                    "not a valid option, did you mean 'for'?"
                } else {
                    "not a valid option"
                };
                self.issue(
                    &key(path, name),
                    message,
                    Some(IssueCode::ExtraKeysNotAllowed),
                );
            }
        }
    }

    fn unexpected(&mut self, path: &[PathPart], value: &Value) {
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| display(value));
        self.issue(path,format!("Unexpected value for condition: '{text}'. Expected a condition, a list of conditions or a valid template"),None);
    }

    fn template(&mut self, value: &Value, path: &[PathPart]) -> Option<String> {
        let source = match value {
            Value::Null => {
                self.issue(path, "template value is None", None);
                return None;
            }
            Value::Object(_) | Value::Array(_) => {
                self.issue(path, "template value should be a string", None);
                return None;
            }
            Value::String(s) => s.trim().to_owned(),
            other => display(other),
        };
        match self.template_parser.template_from_str(&source) {
            Ok(_) => Some(source),
            Err(error) => {
                // MiniJinja and Jinja name the same grammar token differently.
                if error.kind() == minijinja::ErrorKind::SyntaxError
                    && error.detail()
                        == Some("unexpected end of input, expected end of variable block")
                {
                    self.issue(path,"invalid template (TemplateSyntaxError: unexpected end of template, expected 'end of print statement'.)",None);
                } else if self.execution {
                    self.issue(path, format!("invalid template ({error})"), None);
                } else {
                    self.unsupported(
                        path,
                        format!("unmapped template syntax diagnostic: {error}"),
                    );
                }
                None
            }
        }
    }

    fn options(&mut self, map: &Map<String, Value>, path: &[PathPart]) -> Options {
        let alias = map.get("alias").and_then(|value| match value {
            Value::String(value) => Some(value.clone()),
            Value::Bool(_) | Value::Number(_) => Some(display(value)),
            Value::Null => {
                self.issue(&key(path, "alias"), "string value is None", None);
                None
            }
            _ => {
                self.issue(&key(path, "alias"), "value should be a string", None);
                None
            }
        });
        let enabled = map.get("enabled").and_then(|value| {
            if let Some(boolean) = boolean(value) {
                Some(Enabled::Literal(boolean))
            } else if value.is_string() {
                self.template(value, &key(path, "enabled"))
                    .map(Enabled::Template)
            } else {
                self.issue(
                    &key(path, "enabled"),
                    format!("invalid boolean value {}", display(value)),
                    None,
                );
                None
            }
        });
        Options { alias, enabled }
    }

    pub(super) fn list(&mut self, input: &Value, path: &[PathPart]) -> Vec<Checked> {
        match input {
            Value::Null => Vec::new(),
            Value::Array(items) => items
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    let mut at = path.to_vec();
                    at.push(PathPart::Index(idx));
                    self.single(item, &at, false)
                })
                .collect(),
            item => self.single(item, path, false).into_iter().collect(),
        }
    }

    pub(super) fn single(
        &mut self,
        input: &Value,
        path: &[PathPart],
        action: bool,
    ) -> Option<Checked> {
        let Some(map) = input.as_object() else {
            if !action && input.as_str().is_some_and(dynamic) {
                let before = self.errors.len();
                let prior_unsupported = self.unsupported.take();
                let compiled = self.template(input, path);
                self.unsupported = prior_unsupported;
                if compiled.is_some() {
                    return compiled.map(|source| Checked {
                        kind: Kind::Template(source),
                        options: Options::default(),
                        source: path.to_vec(),
                    });
                }
                self.errors.truncate(before);
            }
            self.issue(path, "Expected a dictionary", None);
            return None;
        };
        let selector = map.get(CONDITION).unwrap_or(&Value::Null);
        let explicit = selector.as_str();
        let logical = if map.contains_key(CONDITIONS)
            || map.contains_key(CONDITION) && !selector.is_array()
        {
            explicit.and_then(logic).map(|op| (op, CONDITIONS, true))
        } else if selector.is_array() {
            Some((Logic::And, CONDITION, false))
        } else {
            Logic::KEYS
                .into_iter()
                .find(|(name, _)| map.contains_key(*name))
                .map(|(name, op)| (op, name, false))
        };
        let checkpoint = self.errors.len();
        let options = self.options(map, path);
        let kind = if let Some((op, child_key, explicit)) = logical {
            let fields = if explicit {
                &[CONDITION, CONDITIONS][..]
            } else {
                std::slice::from_ref(&child_key)
            };
            self.extras(map, fields, path, false);
            let children = self
                .required(map, child_key, path)
                .map(|children| self.list(children, &key(path, child_key)))?;
            Kind::Logical(op, children)
        } else {
            match explicit {
                Some("device") => Kind::Device(self.device(map, path)?),
                Some("numeric_state") => {
                    Kind::NumericState(Box::new(self.numeric_state(map, path)?))
                }
                Some("state") => Kind::State(self.state(map, path)?),
                Some("template") => {
                    self.extras(map, &[CONDITION, "value_template"], path, false);
                    let value = self.required(map, "value_template", path)?;
                    Kind::Template(self.template(value, &key(path, "value_template"))?)
                }
                Some(name) if action && dynamic(name) => {
                    self.extras(map, &[CONDITION], path, false);
                    Kind::Template(self.template(selector, &key(path, CONDITION))?)
                }
                Some(name @ ("time" | "sun" | "zone" | "trigger" | "never")) => {
                    if !self.execution {
                        self.unsupported(path, "condition schema outside shorthand validation");
                        return None;
                    }
                    let condition = match name {
                        "time" => Condition::Time(self.time_condition(map, path)),
                        "sun" => Condition::Sun(self.legacy_leaf(
                            map,
                            &[
                                CONDITION,
                                "before",
                                "before_offset",
                                "after",
                                "after_offset",
                            ],
                            path,
                        )?),
                        "zone" => Condition::Zone(self.legacy_leaf(
                            map,
                            &[CONDITION, "entity_id", "zone"],
                            path,
                        )?),
                        "trigger" => {
                            Condition::Trigger(self.legacy_leaf(map, &[CONDITION, "id"], path)?)
                        }
                        _ => {
                            self.unsupported(path, "never condition executor");
                            return None;
                        }
                    };
                    Kind::Legacy(Box::new(condition))
                }
                Some(name) if self.errors.len() == checkpoint => {
                    let mut fields = map.clone();
                    fields.remove(CONDITION);
                    Kind::Custom(name.into(), fields)
                }
                _ => {
                    self.errors.truncate(checkpoint);
                    self.unexpected(path, selector);
                    return None;
                }
            }
        };
        Some(Checked {
            kind,
            options,
            source: path.to_vec(),
        })
    }

    fn legacy_leaf<T: DeserializeOwned>(
        &mut self,
        map: &Map<String, Value>,
        fields: &[&str],
        path: &[PathPart],
    ) -> Option<T> {
        let checkpoint = self.errors.len();
        self.extras(map, fields, path, false);
        if self.errors.len() != checkpoint {
            return None;
        }
        self.legacy_field(Value::Object(map.clone()), path)
    }

    fn legacy_field<T: DeserializeOwned>(&mut self, value: Value, path: &[PathPart]) -> Option<T> {
        serde_json::from_value(value)
            .map_err(|error| self.issue(path, error.to_string(), None))
            .ok()
    }

    fn time_condition(&mut self, map: &Map<String, Value>, path: &[PathPart]) -> TimeCondition {
        const FIELDS: [&str; 4] = [CONDITION, "before", "after", "weekday"];
        self.extras(map, &FIELDS, path, false);
        if FIELDS[1..].iter().all(|name| !map.contains_key(*name)) {
            self.issue(
                path,
                "at least one of ['before', 'after', 'weekday'] is required",
                Some(IssueCode::Required),
            );
        }
        let [before, after] = ["before", "after"].map(|name| {
            map.get(name)
                .and_then(|value| self.time_bound(value, &key(path, name)))
        });
        let weekday = map
            .get("weekday")
            .and_then(|value| self.legacy_field(value.clone(), &key(path, "weekday")))
            .unwrap_or_default();
        TimeCondition {
            after,
            before,
            weekday,
        }
    }

    fn time_bound(&mut self, value: &Value, path: &[PathPart]) -> Option<TimeSpec> {
        let Some(text) = value.as_str() else {
            self.issue(path, "Not a parseable type", None);
            return None;
        };
        if let Ok(time) = text
            .parse::<NaiveTime>()
            .or_else(|_| NaiveTime::parse_from_str(text, "%H:%M"))
        {
            return Some(TimeSpec::Fixed(time));
        }
        if let Ok(id) = text.parse::<EntityId>() {
            if matches!(id.domain(), "input_datetime" | "time" | "sensor") {
                return Some(TimeSpec::Entity(id.to_string()));
            }
        }
        self.issue(path, format!("Invalid time specified: {text}"), None);
        None
    }

    fn device(&mut self, map: &Map<String, Value>, path: &[PathPart]) -> Option<DeviceCondition> {
        let mut string = |name| {
            self.required(map, name, path).and_then(|value| {
                value.as_str().map(str::to_owned).or_else(|| {
                    self.issue(&key(path, name), "expected str", None);
                    None
                })
            })
        };
        let device_id = string("device_id");
        let domain = string("domain");
        let mut data = map.clone();
        for name in [CONDITION, "device_id", "domain", "alias", "enabled"] {
            data.remove(name);
        }
        if data.get("metadata").is_some_and(Value::is_object) {
            data.remove("metadata");
        }
        Some(DeviceCondition {
            device_id: device_id?,
            domain: domain?,
            data,
        })
    }

    fn numeric_state(
        &mut self,
        map: &Map<String, Value>,
        path: &[PathPart],
    ) -> Option<CheckedNumericState> {
        let checkpoint = self.errors.len();
        self.extras(
            map,
            &[
                CONDITION,
                "entity_id",
                "attribute",
                "above",
                "below",
                "value_template",
            ],
            path,
            false,
        );
        let entities = self
            .required(map, "entity_id", path)
            .and_then(|input| self.ids(input, &key(path, "entity_id")));
        let attribute = map.get("attribute").and_then(|input| {
            input.as_str().map(str::to_owned).or_else(|| {
                self.issue(
                    &key(path, "attribute"),
                    "expected str",
                    Some(IssueCode::Type),
                );
                None
            })
        });
        let value_template = map
            .get("value_template")
            .and_then(|input| self.template(input, &key(path, "value_template")));
        let mut threshold = |name| {
            map.get(name)
                .and_then(|input| self.threshold(input, &key(path, name)))
        };
        let (above, below) = (threshold("above"), threshold("below"));
        let bounds = match (above, below) {
            (Some(above), Some(below)) => Bounds::Between { above, below },
            (Some(above), None) => Bounds::Above(above),
            (None, Some(below)) => Bounds::Below(below),
            (None, None) => {
                if self.errors.len() == checkpoint
                    && !map.contains_key("above")
                    && !map.contains_key("below")
                {
                    self.issue(
                        path,
                        "at least one of ['below', 'above'] is required",
                        Some(IssueCode::Required),
                    );
                }
                return None;
            }
        };
        let (entities, unresolved_registry_ids) = entities?;
        Some(CheckedNumericState {
            entities: entity_spec(entities),
            unresolved_registry_ids,
            bounds,
            attribute,
            value_template,
        })
    }

    fn threshold(&mut self, value: &Value, path: &[PathPart]) -> Option<Threshold> {
        const DOMAINS: [&str; 4] = ["input_number", "number", "sensor", "zone"];
        let number = match value {
            Value::String(text) => float_text(text),
            Value::Bool(value) => Some(f64::from(u8::from(*value))),
            _ => value.as_f64(),
        };
        if let Some(number) = number {
            if number.is_finite() {
                return Some(Threshold::Float(number));
            }
            self.unsupported(path, "nonfinite numeric state threshold");
            return None;
        }
        if let Some(id) = value
            .as_str()
            .and_then(|text| text.trim().to_lowercase().parse::<EntityId>().ok())
            .filter(|id| DOMAINS.contains(&id.domain()))
        {
            return Some(Threshold::Reference(id));
        }
        self.issue(path, "expected float", Some(IssueCode::Coerce));
        None
    }

    fn state(&mut self, map: &Map<String, Value>, path: &[PathPart]) -> Option<CheckedState> {
        let mut fields = vec![CONDITION, "entity_id", "state", "match", "attribute", "for"];
        if self.execution {
            fields.push("match_regex");
        }
        self.extras(map, &fields, path, true);
        if map.contains_key("for") && map.contains_key("attribute") {
            self.issue(path, "Cannot use 'for' with an attribute", None);
            return None;
        }
        let ids = self
            .required(map, "entity_id", path)
            .and_then(|value| self.ids(value, &key(path, "entity_id")));
        let state =
            self.required(map, "state", path).and_then(|value| {
                match serde_json::from_value::<StateMatch>(value.clone()) {
                    Ok(value) => Some(value),
                    Err(_) if map.contains_key("attribute") => {
                        self.unsupported(&key(path, "state"), "non-string attribute match");
                        None
                    }
                    Err(_) => {
                        self.issue(&key(path, "state"), "expected str", None);
                        None
                    }
                }
            });
        let mode = match map.get("match") {
            None => MatchMode::All,
            Some(Value::String(value)) if value.eq_ignore_ascii_case("all") => MatchMode::All,
            Some(Value::String(value)) if value.eq_ignore_ascii_case("any") => MatchMode::Any,
            _ => {
                self.issue(&key(path, "match"), "expected 'all' or 'any'", None);
                return None;
            }
        };
        let attribute = match map.get("attribute") {
            Some(Value::String(value)) => Some(value.clone()),
            None => None,
            _ => {
                self.issue(&key(path, "attribute"), "expected str", None);
                return None;
            }
        };
        let explicit_regex = map.contains_key("match_regex");
        let match_regex = match map.get("match_regex") {
            Some(Value::Bool(value)) => *value,
            None => false,
            _ => {
                self.issue(&key(path, "match_regex"), "expected boolean", None);
                return None;
            }
        };
        let (ids, unresolved_registry_ids) = ids?;
        let state = state?;
        let timing = match map.get("for") {
            None => StateTiming::Immediate,
            Some(value) => {
                let at = key(path, "for");
                if references_input_entity(&state) {
                    self.issue(
                        path,
                        "Cannot use 'for' with a state referencing an entity",
                        None,
                    );
                    return None;
                }
                if let Err(error) = period::validate(value) {
                    match error {
                        period::Error::Invalid(message) => self.issue(&at, message, None),
                        period::Error::Templated => {
                            self.unsupported(&at, "templated state duration")
                        }
                    }
                    return None;
                }
                if !self.execution {
                    self.unsupported(&at, "state duration projection");
                }
                StateTiming::Held
            }
        };
        Some(CheckedState {
            state: StateCondition {
                entity_id: entity_spec(ids),
                state,
                attribute,
                r#for: None,
                match_regex,
            },
            mode,
            timing,
            unresolved_registry_ids,
            explicit_regex,
        })
    }

    fn ids(&mut self, value: &Value, path: &[PathPart]) -> Option<(Vec<String>, bool)> {
        let ids: Vec<&str> = match value {
            Value::String(text) => text.split(',').map(str::trim).collect(),
            Value::Array(items) => {
                let Some(ids) = items.iter().map(Value::as_str).collect::<Option<_>>() else {
                    self.issue(path, "Entity IDs must contain strings", None);
                    return None;
                };
                ids
            }
            Value::Null => {
                self.issue(path, "Entity IDs cannot be None", None);
                return None;
            }
            _ => {
                self.issue(path, "Entity IDs must be a string or a list", None);
                return None;
            }
        };
        let mut needs_registry = false;
        let ids = ids
            .into_iter()
            .map(|id| {
                let lower = id.to_lowercase();
                if lower.parse::<EntityId>().is_ok() {
                    Some(lower)
                } else if id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                    needs_registry = true;
                    Some(id.into())
                } else {
                    self.issue(
                        path,
                        format!("Entity {id} is neither a valid entity ID nor a valid UUID"),
                        None,
                    );
                    None
                }
            })
            .collect::<Option<_>>()?;
        Some((ids, needs_registry))
    }
}

fn logic(name: &str) -> Option<Logic> {
    Logic::KEYS
        .into_iter()
        .find_map(|(key, op)| (key == name).then_some(op))
}

pub(super) fn dynamic(value: &str) -> bool {
    ["{{", "{%", "{#"]
        .iter()
        .any(|delimiter| value.contains(delimiter))
}

fn references_input_entity(state: &StateMatch) -> bool {
    static INPUT_ENTITY: OnceLock<Regex> = OnceLock::new();
    let input_entity = INPUT_ENTITY.get_or_init(|| {
        Regex::new(r"^input_(?:select|text|number|boolean|datetime)\.([\da-z_]*[\da-z])$")
            .expect("valid input entity pattern")
    });
    let matches = |id: &str| {
        input_entity
            .captures(id.strip_suffix('\n').unwrap_or(id))
            .and_then(|captures| captures.get(1))
            .is_some_and(|object| {
                let mut chars = object.as_str().chars();
                chars.next();
                !chars.as_str().contains("__")
            })
    };
    match state {
        StateMatch::Single(value) => matches(value),
        StateMatch::List(values) => values.iter().any(|value| matches(value)),
    }
}

pub(super) fn float_text(text: &str) -> Option<f64> {
    let text = text.trim();
    if !text.contains('_') {
        return text.parse().ok();
    }
    let bytes = text.as_bytes();
    // Stock float coercion permits separators only between decimal digits.
    if bytes.iter().enumerate().any(|(i, &byte)| {
        byte == b'_'
            && (i == 0
                || !bytes[i - 1].is_ascii_digit()
                || !bytes.get(i + 1).is_some_and(u8::is_ascii_digit))
    }) {
        return None;
    }
    text.replace('_', "").parse().ok()
}

fn boolean(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(value) => Some(*value),
        Value::Number(value) => value.as_f64().map(|value| value != 0.0),
        Value::String(value) => match value.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "enable" => Some(true),
            "0" | "false" | "no" | "off" | "disable" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

// The upstream diagnostic includes the original mapping order and the display
// of unhashable selectors, rather than the canonical output after validation.
fn display(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => quote(text),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(display).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", quote(key), display(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn quote(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for c in text.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote || c == '\\' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_ascii_control() => out.push_str(&format!("\\x{:02x}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}
