use super::model::{Checked, CheckedState, Enabled, Kind, Logic, MatchMode, Options};
use super::{ConfigError, Issue, IssueCode, PathPart};
use crate::trigger::{option_duration_serde, StateMatch};
use ha_core::draft_input::{DraftInput, DraftKind, DraftObject};
use ha_core::entity_config::entity_ids_or_uuids;
use ha_core::template_validation::python_whitespace;
use ha_template::{validate_draft, DraftValidationError};
use serde_json::Value;

const CONDITION: &str = "condition";
const CONDITIONS: &str = "conditions";
const OPTIONS: [&str; 3] = ["alias", "enabled", "note"];

pub(super) struct Parser {
    pub(super) errors: Vec<Issue>,
    pub(super) unsupported: Option<ConfigError>,
}

fn key(path: &[PathPart], name: &str) -> Vec<PathPart> {
    let mut path = path.to_vec();
    path.push(PathPart::Key(name.into()));
    path
}

impl Parser {
    pub(super) fn new() -> Self {
        Self {
            errors: Vec::new(),
            unsupported: None,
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

    fn absorb(&mut self, other: Self) {
        self.errors.extend(other.errors);
        self.unsupported = self.unsupported.take().or(other.unsupported);
    }

    // Walk the mapping once in source order. Each field, even a nested list,
    // contributes its issues at that point; missing fields come last.
    fn fields(
        &mut self,
        map: &DraftObject,
        path: &[PathPart],
        allowed: &[&str],
        required: &[&str],
        mut visit: impl FnMut(&mut Self, &str, &DraftInput, &[PathPart]),
    ) -> Options {
        let mut options = Options::default();
        for (name, value) in map.iter() {
            let at = key(path, name);
            if self.option(&mut options, name, value, &at) {
                continue;
            }
            if allowed.contains(&name.as_str()) {
                visit(self, name, value, &at);
            } else if name != "note" || !value.is_string() {
                self.errors.push(Issue::extra_key(
                    path,
                    name,
                    allowed.iter().chain(&OPTIONS).copied(),
                ));
            }
        }
        for &name in required.iter().filter(|&&name| !map.contains_key(name)) {
            self.issue(
                &key(path, name),
                "required key not provided",
                Some(IssueCode::Required),
            );
        }
        options
    }

    fn unexpected(&mut self, path: &[PathPart], value: &DraftInput) {
        let text = value
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| display(value));
        self.issue(path,format!("Unexpected value for condition: '{text}'. Expected a condition, a list of conditions or a valid template"),None);
    }

    fn template(&mut self, value: &DraftInput, path: &[PathPart]) -> Option<String> {
        self.template_result(checked_template(value), path)
    }

    fn template_result(
        &mut self,
        result: Result<String, DraftValidationError>,
        path: &[PathPart],
    ) -> Option<String> {
        match result {
            Ok(source) => Some(source),
            Err(DraftValidationError::Invalid(message)) => {
                self.issue(path, message, None);
                None
            }
            Err(DraftValidationError::Unsupported(feature)) => {
                self.unsupported(path, feature);
                None
            }
        }
    }

    fn option(
        &mut self,
        options: &mut Options,
        name: &str,
        value: &DraftInput,
        path: &[PathPart],
    ) -> bool {
        match name {
            "alias" => options.alias = self.alias(value, path),
            "enabled" => options.enabled = self.enabled(value, path),
            _ => return false,
        }
        true
    }

    fn alias(&mut self, value: &DraftInput, path: &[PathPart]) -> Option<String> {
        match value.kind() {
            DraftKind::Bool(_) | DraftKind::Number(_) => Some(display(value)),
            DraftKind::Null => {
                self.issue(path, "string value is None", None);
                None
            }
            DraftKind::String(value) => Some(value.into()),
            _ => {
                self.issue(path, "value should be a string", None);
                None
            }
        }
    }

    fn enabled(&mut self, value: &DraftInput, path: &[PathPart]) -> Option<Enabled> {
        if let Some(boolean) = boolean(value) {
            Some(Enabled::Literal(boolean))
        } else if let Some(source) = value.as_str() {
            let result = checked_template(value).map_err(|error| match error {
                // Stock tries boolean first and reports that alternative's
                // diagnostic when both the boolean and template are invalid.
                DraftValidationError::Invalid(_) => DraftValidationError::Invalid(format!(
                    "invalid boolean value {}",
                    source.trim().to_lowercase()
                )),
                other => other,
            });
            self.template_result(result, path).map(Enabled::Template)
        } else {
            self.issue(
                path,
                format!("invalid boolean value {}", display(value)),
                None,
            );
            None
        }
    }

    pub(super) fn list(&mut self, input: &DraftInput, path: &[PathPart]) -> Vec<Checked> {
        match input.kind() {
            DraftKind::Array(items) => items
                .iter()
                .enumerate()
                .filter_map(|(idx, item)| {
                    let mut at = path.to_vec();
                    at.push(PathPart::Index(idx));
                    self.single(item, &at, false)
                })
                .collect(),
            DraftKind::Null => Vec::new(),
            _ => self.single(input, path, false).into_iter().collect(),
        }
    }

    pub(super) fn single(
        &mut self,
        input: &DraftInput,
        path: &[PathPart],
        action: bool,
    ) -> Option<Checked> {
        let Some(map) = input.as_object() else {
            if !action && input.as_str().is_some_and(dynamic) {
                match checked_template(input) {
                    Ok(source) => {
                        return Some(Checked {
                            kind: Kind::Template(source),
                            options: Options::default(),
                        })
                    }
                    Err(DraftValidationError::Unsupported(feature)) => {
                        self.unsupported(path, feature);
                        return None;
                    }
                    Err(DraftValidationError::Invalid(_)) => {}
                }
            }
            self.issue(path, "Expected a dictionary", None);
            return None;
        };
        let selector = map.get(CONDITION).unwrap_or(&DraftInput::NULL);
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
                .find(|(name, _)| map.contains_key(name))
                .map(|(name, op)| (op, name, false))
        };
        if let Some((op, child_key, explicit)) = logical {
            let allowed = if explicit {
                &[CONDITION, CONDITIONS][..]
            } else {
                std::slice::from_ref(&child_key)
            };
            let mut children = None;
            let options = self.fields(
                map,
                path,
                allowed,
                &[child_key],
                |parser, name, value, at| {
                    if name == child_key {
                        children = Some(parser.list(value, at));
                    }
                },
            );
            return Some(Checked {
                kind: Kind::Logical(op, children?),
                options,
            });
        }
        match explicit {
            Some("state") => {
                let mut local = Self::new();
                let checked = local.state(map, path);
                self.absorb(local);
                checked
            }
            Some("template") => self.template_condition(map, path, "value_template"),
            Some(
                name @ ("device" | "numeric_state" | "time" | "sun" | "zone" | "trigger" | "never"),
            ) => {
                self.options(map, path);
                self.unsupported(path, format!("{name} condition outside draft validation"));
                None
            }
            Some(name) => {
                if action && dynamic(name) {
                    let mut local = Self::new();
                    let template = local.template_condition(map, path, CONDITION);
                    if local.errors.is_empty() {
                        // An unimplemented template cannot be certified as custom.
                        self.absorb(local);
                        return template;
                    }
                }
                self.custom(map, selector, path)
            }
            None => {
                self.unexpected(path, selector);
                None
            }
        }
    }

    fn template_condition(
        &mut self,
        map: &DraftObject,
        path: &[PathPart],
        source_key: &str,
    ) -> Option<Checked> {
        let mut source = None;
        let options = self.fields(
            map,
            path,
            &[CONDITION, source_key],
            &[source_key],
            |parser, name, value, at| {
                if name == source_key {
                    source = parser.template(value, at);
                }
            },
        );
        Some(Checked {
            kind: Kind::Template(source?),
            options,
        })
    }

    fn options(&mut self, map: &DraftObject, path: &[PathPart]) -> Options {
        let mut options = Options::default();
        for (key_name, value) in map.iter() {
            self.option(&mut options, key_name, value, &key(path, key_name));
        }
        options
    }

    fn custom(
        &mut self,
        map: &DraftObject,
        selector: &DraftInput,
        path: &[PathPart],
    ) -> Option<Checked> {
        let checkpoint = self.errors.len();
        let options = self.options(map, path);
        if self.errors.len() != checkpoint {
            self.errors.truncate(checkpoint);
            self.unexpected(path, selector);
            return None;
        }
        Some(Checked {
            kind: Kind::Custom(map.clone()),
            options,
        })
    }

    fn state(&mut self, map: &DraftObject, path: &[PathPart]) -> Option<Checked> {
        let has_attribute = map.contains_key("attribute");
        let mut ids = None;
        let mut state = None;
        let mut mode = MatchMode::All;
        let mut attribute = None;
        let options = self.fields(
            map,
            path,
            &[CONDITION, "entity_id", "state", "match", "attribute", "for"],
            &["entity_id", "state"],
            |parser, name, value, at| match name {
                "entity_id" => {
                    ids = entity_ids_or_uuids(value)
                        .map_err(|error| parser.issue(at, error.to_string(), None))
                        .ok()
                }
                "state" if has_attribute => state = text_state(value),
                "state" => state = parser.state_match(value, at),
                "match" => match value.as_str() {
                    Some(value) if value.eq_ignore_ascii_case("all") => mode = MatchMode::All,
                    Some(value) if value.eq_ignore_ascii_case("any") => mode = MatchMode::Any,
                    _ => parser.issue(at, "expected 'all' or 'any'", Some(IssueCode::NoMatch)),
                },
                "attribute" => match value.as_str() {
                    Some(value) => attribute = Some(value.to_owned()),
                    None => parser.issue(at, "expected str", Some(IssueCode::Type)),
                },
                "for" => parser.state_period(value, at),
                _ => {}
            },
        );
        if !self.errors.is_empty() || self.unsupported.is_some() {
            return None;
        }
        if map.contains_key("for") {
            if has_attribute {
                self.issue(path, "Cannot use 'for' with an attribute", None);
            } else {
                self.unsupported(&key(path, "for"), "state duration projection");
            }
            return None;
        }
        // Stock accepts arbitrary attribute states. That does not mean the
        // current draft model can project them.
        let state = state.or_else(|| {
            self.unsupported(&key(path, "state"), "non-string attribute match");
            None
        })?;
        Some(Checked {
            kind: Kind::State(CheckedState {
                entity_ids: ids?,
                state,
                attribute,
                mode,
            }),
            options,
        })
    }

    fn state_period(&mut self, value: &DraftInput, path: &[PathPart]) {
        // Only classify the safe overlap with the existing literal parser until
        // the shared configuration-period validator can be used here. The
        // trigger parser's two-field units differ, so never use its result.
        let bounded_seconds = |seconds: f64| (0.0..=f64::from(u32::MAX)).contains(&seconds);
        if matches!(value.kind(), DraftKind::Number(number) if number.as_f64().is_some_and(bounded_seconds))
        {
            return;
        }
        if let Some(text) = value.as_str().filter(|text| text.is_ascii()) {
            if text.trim().parse::<f64>().is_ok_and(bounded_seconds)
                || (text.len() <= 12
                    && text
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || byte == b':')
                    && option_duration_serde::deserialize(&Value::String(text.into())).is_ok())
            {
                return;
            }
            if !dynamic(text)
                && !text.contains(':')
                && text.replace('_', "").trim().parse::<f64>().is_err()
            {
                let offset = text.strip_prefix(['-', '+']).unwrap_or(text);
                self.issue(
                    path,
                    format!("offset {offset} should be format 'HH:MM', 'HH:MM:SS' or 'HH:MM:SS.F'"),
                    None,
                );
                return;
            }
        }
        self.unsupported(path, "state duration validation");
    }

    fn state_match(&mut self, value: &DraftInput, path: &[PathPart]) -> Option<StateMatch> {
        if let Some(state) = text_state(value) {
            return Some(state);
        }
        if let Some(items) = value.as_array() {
            for (index, _) in items
                .iter()
                .enumerate()
                .filter(|(_, item)| !item.is_string())
            {
                let mut at = path.to_vec();
                at.push(PathPart::Index(index));
                self.issue(&at, "expected str", Some(IssueCode::Type));
            }
        } else {
            self.issue(path, "expected str", Some(IssueCode::Type));
        }
        None
    }
}

fn text_state(value: &DraftInput) -> Option<StateMatch> {
    match value.kind() {
        DraftKind::Array(items) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(StateMatch::List),
        DraftKind::String(state) => Some(StateMatch::Single(state.into())),
        _ => None,
    }
}

fn logic(name: &str) -> Option<Logic> {
    Logic::KEYS
        .into_iter()
        .find_map(|(key, op)| (key == name).then_some(op))
}

fn checked_template(value: &DraftInput) -> Result<String, DraftValidationError> {
    let source = match value.kind() {
        DraftKind::Null => {
            return Err(DraftValidationError::Invalid(
                "template value is None".into(),
            ))
        }
        DraftKind::Object(_) | DraftKind::Array(_) => {
            return Err(DraftValidationError::Invalid(
                "template value should be a string".into(),
            ));
        }
        DraftKind::String(source) => source.trim().to_owned(),
        _ => display(value),
    };
    validate_draft(&source)?;
    Ok(source)
}

pub(super) fn dynamic(value: &str) -> bool {
    ["{{", "{%", "{#"]
        .iter()
        .any(|delimiter| value.contains(delimiter))
}

fn boolean(value: &DraftInput) -> Option<bool> {
    match value.kind() {
        DraftKind::Bool(value) => Some(value),
        DraftKind::Number(value) => value.as_f64().map(|value| value != 0.0),
        DraftKind::String(value) => {
            let normalized = value.trim_matches(python_whitespace).to_ascii_lowercase();
            match normalized.as_str() {
                "1" | "true" | "yes" | "on" | "enable" => Some(true),
                "0" | "false" | "no" | "off" | "disable" => Some(false),
                _ => None,
            }
        }
        _ => None,
    }
}

// The upstream diagnostic includes the original mapping order and the display
// of unhashable selectors, rather than the canonical output after validation.
fn display(value: &DraftInput) -> String {
    match value.kind() {
        DraftKind::Array(items) => format!(
            "[{}]",
            items.iter().map(display).collect::<Vec<_>>().join(", ")
        ),
        DraftKind::Bool(value) => if value { "True" } else { "False" }.into(),
        DraftKind::Null => "None".into(),
        DraftKind::Number(number) => number.to_string(),
        DraftKind::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", quote(key), display(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        DraftKind::String(text) => quote(text),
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
