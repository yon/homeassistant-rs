//! Checked condition configuration in a script sequence.

use super::{Action, ConditionAction};
use ha_automation::condition::config::{
    self, ConditionStep, ConfigError, Issue, IssueCode, Normalized, PathPart, Report, Schema,
};
use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};

const CONDITION_KEYS: [&str; 4] = ["condition", "and", "or", "not"];

#[derive(Clone, Copy)]
enum Owner {
    Delay,
    WaitTemplate,
    Condition,
    Event,
    Device,
    Scene,
    Repeat,
    Choose,
    WaitForTrigger,
    Variables,
    If,
    Service,
    Stop,
    Parallel,
    Sequence,
    SetConversationResponse,
}

impl Owner {
    fn select(map: &Map<String, Value>) -> Option<Self> {
        // Pinned HA config_validation.ACTIONS_MAP order, independent of input key order.
        [
            ("delay", Self::Delay),
            ("wait_template", Self::WaitTemplate),
            ("condition", Self::Condition),
            ("and", Self::Condition),
            ("or", Self::Condition),
            ("not", Self::Condition),
            ("event", Self::Event),
            ("device_id", Self::Device),
            ("scene", Self::Scene),
            ("repeat", Self::Repeat),
            ("choose", Self::Choose),
            ("wait_for_trigger", Self::WaitForTrigger),
            ("variables", Self::Variables),
            ("if", Self::If),
            ("action", Self::Service),
            ("service", Self::Service),
            ("service_template", Self::Service),
            ("stop", Self::Stop),
            ("parallel", Self::Parallel),
            ("sequence", Self::Sequence),
            ("set_conversation_response", Self::SetConversationResponse),
        ]
        .into_iter()
        .find_map(|(key, owner)| map.contains_key(key).then_some(owner))
    }

    fn reject_condition_options(
        self,
        map: &Map<String, Value>,
        path: &[PathPart],
    ) -> Result<(), ConfigError> {
        if !matches!(self, Self::Delay | Self::WaitTemplate) {
            return Ok(());
        }
        let errors: Vec<_> = CONDITION_KEYS
            .into_iter()
            .filter(|name| map.contains_key(*name))
            .map(|name| Issue {
                path: key(path, name),
                message: "not a valid option".into(),
                code: Some(IssueCode::ExtraKeysNotAllowed),
            })
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigError::Invalid(errors))
        }
    }
}

fn at(path: &[PathPart], part: PathPart) -> Vec<PathPart> {
    let mut path = path.to_vec();
    path.push(part);
    path
}

fn key(path: &[PathPart], name: &str) -> Vec<PathPart> {
    at(path, PathPart::Key(name.into()))
}

#[derive(Debug)]
enum CheckedAction {
    Condition(Normalized),
    If {
        conditions: Normalized,
        then: Vec<CheckedAction>,
        otherwise: Option<Vec<CheckedAction>>,
    },
}

#[derive(Debug)]
pub struct NormalizedScript(Vec<CheckedAction>);

impl Serialize for NormalizedScript {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut report = Report {
            value: Value::Null,
            templates: Vec::new(),
        };
        report.value = project_sequence(&self.0, &[], &mut report);
        report.serialize(serializer)
    }
}

fn project_sequence(actions: &[CheckedAction], path: &[PathPart], report: &mut Report) -> Value {
    Value::Array(actions.iter().enumerate().map(|(idx,action)| {
        let path = at(path,PathPart::Index(idx));
        match action {
            CheckedAction::Condition(condition) => project_condition(condition,&path,report),
            CheckedAction::If {conditions,then,otherwise} => {
                let mut value = json!({"if":project_condition(conditions,&key(&path,"if"),report),"then":project_sequence(then,&key(&path,"then"),report)});
                if let Some(actions) = otherwise { value["else"] = project_sequence(actions,&key(&path,"else"),report); }
                value
            }
        }
    }).collect())
}

fn project_condition(condition: &Normalized, path: &[PathPart], report: &mut Report) -> Value {
    let mut condition = condition.report_at(path);
    report.templates.append(&mut condition.templates);
    condition.value
}

/// Validate script condition actions, including conditions nested inside `if`.
pub fn normalize_script(input: &Value) -> Result<NormalizedScript, ConfigError> {
    sequence(input, &[]).map(NormalizedScript)
}

fn sequence(input: &Value, path: &[PathPart]) -> Result<Vec<CheckedAction>, ConfigError> {
    match input {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => collect(
            items
                .iter()
                .enumerate()
                .map(|(idx, item)| checked_action(item, &at(path, PathPart::Index(idx)))),
        ),
        item => checked_action(item, path).map(|item| vec![item]),
    }
}

fn collect<T>(
    items: impl IntoIterator<Item = Result<T, ConfigError>>,
) -> Result<Vec<T>, ConfigError> {
    let mut values = Vec::new();
    let mut problems = Vec::new();
    for item in items {
        match item {
            Ok(value) => values.push(value),
            Err(ConfigError::Invalid(mut errors)) => problems.append(&mut errors),
            Err(unsupported) => return Err(unsupported),
        }
    }
    if problems.is_empty() {
        Ok(values)
    } else {
        Err(ConfigError::Invalid(problems))
    }
}

fn checked_action(input: &Value, path: &[PathPart]) -> Result<CheckedAction, ConfigError> {
    let invalid = |path: Vec<PathPart>, message: &str, code| {
        ConfigError::Invalid(vec![Issue {
            path,
            message: message.into(),
            code,
        }])
    };
    let map = input
        .as_object()
        .ok_or_else(|| invalid(path.to_vec(), "expected dictionary", None))?;
    let owner = Owner::select(map)
        .ok_or_else(|| invalid(path.to_vec(), "Unable to determine action", None))?;
    owner.reject_condition_options(map, path)?;
    match owner {
        Owner::Condition => {
            config::normalize_at(Schema::ConditionAction, input, path).map(CheckedAction::Condition)
        }
        Owner::If => {
            let required = |name| {
                map.get(name).ok_or_else(|| {
                    invalid(
                        key(path, name),
                        "required key not provided",
                        Some(IssueCode::Required),
                    )
                })
            };
            let conditions =
                config::normalize_at(Schema::Conditions, required("if")?, &key(path, "if"))?;
            for name in map.keys() {
                if !["if", "then", "else"].contains(&name.as_str()) {
                    return Err(ConfigError::Unsupported {
                        path: key(path, name),
                        feature: "options on script if action".into(),
                    });
                }
            }
            let then = sequence(required("then")?, &key(path, "then"))?;
            let otherwise = map
                .get("else")
                .map(|items| sequence(items, &key(path, "else")))
                .transpose()?;
            Ok(CheckedAction::If {
                conditions,
                then,
                otherwise,
            })
        }
        _ => Err(ConfigError::Unsupported {
            path: path.to_vec(),
            feature: "script action schema outside condition validation".into(),
        }),
    }
}

/// Select the action before decoding its payload. `None` is a checked disabled step.
pub(crate) fn executable_action(input: &Value) -> Result<Option<Action>, String> {
    fn decode<T: serde::de::DeserializeOwned>(
        input: &Value,
        wrap: impl FnOnce(T) -> Action,
    ) -> Result<Action, String> {
        T::deserialize(input)
            .map(wrap)
            .map_err(|error| error.to_string())
    }

    let map = input.as_object().ok_or("expected dictionary")?;
    let owner = Owner::select(map).ok_or("Unable to determine action")?;
    owner
        .reject_condition_options(map, &[])
        .map_err(|error| error.to_string())?;
    let action = match owner {
        Owner::Choose => decode(input, Action::Choose),
        Owner::Condition => {
            let ConditionStep::Evaluate { condition, alias } =
                config::executable_action(input).map_err(|error| error.to_string())?
            else {
                return Ok(None);
            };
            Ok(Action::Condition(ConditionAction {
                alias,
                condition,
                enabled: true,
            }))
        }
        Owner::Delay => decode(input, Action::Delay),
        Owner::Device | Owner::SetConversationResponse => {
            Err("selected script action has no native executor".into())
        }
        Owner::Event => decode(input, Action::Event),
        Owner::If => decode(input, Action::If),
        Owner::Parallel => decode(input, Action::Parallel),
        Owner::Repeat => decode(input, Action::Repeat),
        Owner::Scene => decode(input, Action::Scene),
        Owner::Sequence => decode(input, Action::Sequence),
        Owner::Service => decode(input, Action::Service),
        Owner::Stop => decode(input, Action::Stop),
        Owner::Variables => decode(input, Action::Variables),
        Owner::WaitForTrigger => decode(input, Action::WaitForTrigger),
        Owner::WaitTemplate => decode(input, Action::WaitTemplate),
    }?;
    Ok(Some(action))
}

#[cfg(test)]
mod tests;
