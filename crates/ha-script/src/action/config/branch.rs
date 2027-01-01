//! Admit every arm before evaluating the branch or running a step.

use super::{at, decode_action, invalid, key, Owner};
use crate::action::ChooseConditions;
use ha_automation::condition::config::{self, ConfigError, IssueCode, PathPart, Schema};
use ha_template::{TemplateEngine, TemplateResult};
use serde_json::{Map, Value};

// Count JSON containers, including those in guards and action payloads. Check
// before any recursive condition parsing, deserialization or subtree cloning.
const MAX_DEPTH: usize = 64;

#[derive(Debug)]
pub(crate) struct Branch<'a> {
    enabled: Enabled<'a>,
    arms: Vec<Arm<'a>>,
    fallback: &'a [Value],
}

#[derive(Debug)]
enum Enabled<'a> {
    Literal(bool),
    Template(&'a str),
}

#[derive(Debug)]
struct Arm<'a> {
    guard: &'a Value,
    path: Vec<PathPart>,
    body: &'a [Value],
}

impl<'a> Branch<'a> {
    pub(super) fn admit(
        owner: Owner,
        input: &'a Value,
        map: &'a Map<String, Value>,
    ) -> Result<Self, ConfigError> {
        check_depth(input, 0, &mut Vec::new())?;
        Self::check(owner, map, &[])
    }

    fn check(
        owner: Owner,
        map: &'a Map<String, Value>,
        path: &[PathPart],
    ) -> Result<Self, ConfigError> {
        metadata(map, path)?;
        if map
            .get("continue_on_error")
            .is_some_and(|value| boolean(value).is_none())
        {
            return Err(invalid(
                key(path, "continue_on_error"),
                "invalid boolean value",
                None,
            ));
        }
        let enabled = Enabled::check(map.get("enabled"), &key(path, "enabled"))?;
        let (arms, fallback) = match owner {
            Owner::Choose => {
                let choose_path = key(path, "choose");
                let mut arms = Vec::new();
                for (choice, path) in items(required(map, path, "choose")?, &choose_path) {
                    let choice = choice
                        .as_object()
                        .ok_or_else(|| invalid(path.clone(), "expected dictionary", None))?;
                    metadata(choice, &path)?;
                    if let Some(name) = choice.keys().find(|name| {
                        !matches!(name.as_str(), "alias" | "note" | "conditions" | "sequence")
                    }) {
                        return Err(invalid(
                            key(&path, name),
                            "not a valid option",
                            Some(IssueCode::ExtraKeysNotAllowed),
                        ));
                    }
                    arms.push(Arm::check(choice, &path, "conditions", "sequence")?);
                }
                (arms, optional_body(map, path, "default")?)
            }
            Owner::If => (
                vec![Arm::check(map, path, "if", "then")?],
                optional_body(map, path, "else")?,
            ),
            _ => unreachable!("only if and choose are branches"),
        };
        Ok(Self {
            enabled,
            arms,
            fallback,
        })
    }

    pub(crate) fn enabled(
        &self,
        engine: &TemplateEngine,
        context: impl FnOnce() -> Value,
    ) -> TemplateResult<bool> {
        match self.enabled {
            Enabled::Literal(value) => Ok(value),
            Enabled::Template(source) => engine.render_truth_with_context(source, context()),
        }
    }

    pub(crate) fn select<E>(
        &self,
        invalid_guard: impl Fn(ConfigError) -> E,
        mut evaluate: impl FnMut(&ChooseConditions) -> Result<bool, E>,
    ) -> Result<&'a [Value], E> {
        for arm in &self.arms {
            // Executability is only required when this guard is reached. A timed
            // condition in a skipped arm still had its structure checked.
            let guard = ChooseConditions::try_from(arm.guard)
                .map_err(|error| invalid_guard(invalid(arm.path.clone(), &error, None)))?;
            if evaluate(&guard)? {
                return Ok(arm.body);
            }
        }
        Ok(self.fallback)
    }
}

impl<'a> Arm<'a> {
    fn check(
        map: &'a Map<String, Value>,
        path: &[PathPart],
        guard: &str,
        body: &str,
    ) -> Result<Self, ConfigError> {
        let guard_path = key(path, guard);
        let guard = required(map, path, guard)?;
        config::validate_for_skip_at(Schema::Conditions, guard, &guard_path)?;
        let body = validate_body(required(map, path, body)?, &key(path, body))?;
        Ok(Self {
            guard,
            path: guard_path,
            body,
        })
    }
}

impl<'a> Enabled<'a> {
    fn check(input: Option<&'a Value>, path: &[PathPart]) -> Result<Self, ConfigError> {
        let Some(input) = input else {
            return Ok(Self::Literal(true));
        };
        if let Some(value) = boolean(input) {
            return Ok(Self::Literal(value));
        }
        let source = input
            .as_str()
            .ok_or_else(|| invalid(path.to_vec(), "expected a boolean or template", None))?
            .trim();
        TemplateEngine::validate_syntax(source).map_err(|error| {
            invalid(path.to_vec(), &format!("invalid template ({error})"), None)
        })?;
        Ok(Self::Template(source))
    }
}

fn boolean(input: &Value) -> Option<bool> {
    match input {
        Value::Bool(value) => Some(*value),
        Value::Number(number) => number.as_f64().map(|value| value != 0.0),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" | "on" | "enable" => Some(true),
            "0" | "false" | "no" | "off" | "disable" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn check_depth(input: &Value, depth: usize, path: &mut Vec<PathPart>) -> Result<(), ConfigError> {
    if depth >= MAX_DEPTH && (input.is_object() || input.is_array()) {
        return Err(invalid(
            path.clone(),
            "branch configuration nesting exceeds 64 containers",
            None,
        ));
    }
    match input {
        Value::Object(map) => {
            for (name, child) in map {
                path.push(PathPart::Key(name.clone()));
                check_depth(child, depth + 1, path)?;
                path.pop();
            }
        }
        Value::Array(list) => {
            for (index, child) in list.iter().enumerate() {
                path.push(PathPart::Index(index));
                check_depth(child, depth + 1, path)?;
                path.pop();
            }
        }
        _ => {}
    }
    Ok(())
}

fn required<'a>(
    map: &'a Map<String, Value>,
    path: &[PathPart],
    name: &str,
) -> Result<&'a Value, ConfigError> {
    map.get(name).ok_or_else(|| {
        invalid(
            key(path, name),
            "required key not provided",
            Some(IssueCode::Required),
        )
    })
}

fn metadata(map: &Map<String, Value>, path: &[PathPart]) -> Result<(), ConfigError> {
    for name in ["alias", "note"] {
        if map
            .get(name)
            .is_some_and(|value| value.is_null() || value.is_array() || value.is_object())
        {
            return Err(invalid(
                key(path, name),
                "expected a string",
                Some(IssueCode::Type),
            ));
        }
    }
    Ok(())
}

fn as_list(input: &Value) -> &[Value] {
    match input {
        Value::Null => &[],
        Value::Array(items) => items,
        item => std::slice::from_ref(item),
    }
}

fn items<'a, 'p>(
    input: &'a Value,
    path: &'p [PathPart],
) -> impl Iterator<Item = (&'a Value, Vec<PathPart>)> + use<'a, 'p> {
    as_list(input).iter().enumerate().map(|(index, item)| {
        let path = if input.is_array() {
            at(path, PathPart::Index(index))
        } else {
            path.to_vec()
        };
        (item, path)
    })
}

fn optional_body<'a>(
    map: &'a Map<String, Value>,
    path: &[PathPart],
    name: &str,
) -> Result<&'a [Value], ConfigError> {
    map.get(name)
        .map_or(Ok(&[]), |body| validate_body(body, &key(path, name)))
}

fn validate_body<'a>(input: &'a Value, path: &[PathPart]) -> Result<&'a [Value], ConfigError> {
    for (item, path) in items(input, path) {
        let (owner, map) = Owner::checked(item, &path)?;
        match owner {
            Owner::Choose | Owner::If => {
                Branch::check(owner, map, &path)?;
            }
            Owner::Condition => config::validate_for_skip_at(Schema::ConditionAction, item, &path)?,
            _ => {
                // Use the same payload decoder the executor uses for this owner.
                decode_action(owner, item).map_err(|error| invalid(path.clone(), &error, None))?;
                match owner {
                    Owner::Parallel => {
                        let parallel_path = key(&path, "parallel");
                        for (branch, path) in items(&map["parallel"], &parallel_path) {
                            validate_body(branch, &path)?;
                        }
                    }
                    Owner::Repeat => {
                        let repeat_path = key(&path, "repeat");
                        let repeat = &map["repeat"];
                        validate_body(&repeat["sequence"], &key(&repeat_path, "sequence"))?;
                    }
                    Owner::Sequence => {
                        validate_body(required(map, &path, "sequence")?, &key(&path, "sequence"))?;
                    }
                    _ => {}
                }
            }
        }
    }
    Ok(as_list(input))
}
