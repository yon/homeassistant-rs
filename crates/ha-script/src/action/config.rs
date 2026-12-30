//! Checked condition configuration in a script sequence.

use super::{Action, ConditionAction};
use ha_automation::condition::config::{
    self, ConditionStep, ConfigError, Issue, IssueCode, Normalized, PathPart, Report, Schema,
};
use ha_template::TemplateEngine;
use serde::de::DeserializeOwned;
use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};

mod branch;
pub(crate) use branch::Branch;

const BASE_OPTIONS: [&str; 4] = ["alias", "note", "continue_on_error", "enabled"];
const SERVICE_NAMES: [&str; 3] = ["action", "service", "service_template"];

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

type OwnerRule = (
    Owner,
    &'static [&'static str],
    Option<&'static [&'static str]>,
);

impl Owner {
    fn checked<'a>(
        input: &'a Value,
        path: &[PathPart],
    ) -> Result<(Self, &'a Map<String, Value>), ConfigError> {
        // Keep the pinned ACTIONS_MAP order. The same row owns selection and allowed keys.
        // The condition schema checks its own options. Device actions accept integration fields.
        let owners: &[OwnerRule] = &[
            (Self::Delay, &["delay"], Some(&[])),
            (
                Self::WaitTemplate,
                &["wait_template"],
                Some(&["timeout", "continue_on_timeout"]),
            ),
            (Self::Condition, &["condition", "and", "or", "not"], None),
            (
                Self::Event,
                &["event"],
                Some(&["event_data", "event_data_template"]),
            ),
            (Self::Device, &["device_id"], None),
            (Self::Scene, &["scene"], Some(&[])),
            (Self::Repeat, &["repeat"], Some(&[])),
            (Self::Choose, &["choose"], Some(&["default"])),
            (
                Self::WaitForTrigger,
                &["wait_for_trigger"],
                Some(&["timeout", "continue_on_timeout"]),
            ),
            (Self::Variables, &["variables"], Some(&[])),
            (Self::If, &["if"], Some(&["then", "else"])),
            (
                Self::Service,
                &SERVICE_NAMES,
                Some(&[
                    "data",
                    "data_template",
                    "entity_id",
                    "target",
                    "response_variable",
                    "metadata",
                ]),
            ),
            (Self::Stop, &["stop"], Some(&["error", "response_variable"])),
            (Self::Parallel, &["parallel"], Some(&[])),
            (Self::Sequence, &["sequence"], Some(&["metadata"])),
            (
                Self::SetConversationResponse,
                &["set_conversation_response"],
                Some(&[]),
            ),
        ];
        let map = input
            .as_object()
            .ok_or_else(|| invalid(path.to_vec(), "expected dictionary", None))?;
        let &(owner, keys, options) = owners
            .iter()
            .find(|(_, keys, _)| keys.iter().any(|name| map.contains_key(*name)))
            .ok_or_else(|| invalid(path.to_vec(), "Unable to determine action", None))?;
        if matches!(owner, Self::Service) {
            check_service_name(map, path)?;
        }
        let Some(options) = options else {
            return Ok((owner, map));
        };
        let errors: Vec<_> = map
            .keys()
            .map(String::as_str)
            .filter(|name| {
                !BASE_OPTIONS.contains(name) && !keys.contains(name) && !options.contains(name)
            })
            .map(|name| Issue {
                path: key(path, name),
                message: "not a valid option".into(),
                code: Some(IssueCode::ExtraKeysNotAllowed),
            })
            .collect();
        if errors.is_empty() {
            Ok((owner, map))
        } else {
            Err(ConfigError::Invalid(errors))
        }
    }
}

fn check_service_name(map: &Map<String, Value>, path: &[PathPart]) -> Result<(), ConfigError> {
    let mut names = SERVICE_NAMES
        .iter()
        .filter_map(|&spelling| map.get(spelling).map(|name| (spelling, name)));
    let Some((spelling, name)) = names.next() else {
        return Err(invalid(
            path.to_vec(),
            "required service name not provided",
            Some(IssueCode::Required),
        ));
    };
    if names.next().is_some() {
        if map.contains_key("service") && map.contains_key("action") {
            return Err(invalid(
                path.to_vec(),
                "Cannot specify both 'service' and 'action'. Please use 'action' only.",
                None,
            ));
        }
        return Err(invalid(
            key(path, "<service name>"),
            "two or more values in the same group of exclusion 'service name'",
            None,
        ));
    }
    let Some(name) = name.as_str() else {
        return Err(invalid(
            key(path, spelling),
            "expected a service name string",
            Some(IssueCode::Type),
        ));
    };
    if TemplateEngine::is_template(name) {
        return Err(ConfigError::Unsupported {
            path: key(path, spelling),
            feature: "templated script service names".into(),
        });
    }
    Ok(())
}

fn invalid(path: Vec<PathPart>, message: &str, code: Option<IssueCode>) -> ConfigError {
    ConfigError::Invalid(vec![Issue {
        path,
        message: message.into(),
        code,
    }])
}

fn decode<T: DeserializeOwned>(input: &Value) -> Result<T, String> {
    T::deserialize(input).map_err(|error| error.to_string())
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
    let (owner, map) = Owner::checked(input, path)?;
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
            if let Some(name) = map
                .keys()
                .find(|name| BASE_OPTIONS.contains(&name.as_str()))
            {
                return Err(ConfigError::Unsupported {
                    path: key(path, name),
                    feature: "options on script if action".into(),
                });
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

#[derive(Debug)]
pub(crate) enum Executable<'a> {
    Action(Action),
    Branch(Branch<'a>),
}

/// Select the action before decoding its payload. `None` is a checked disabled step.
pub(crate) fn executable_action(input: &Value) -> Result<Option<Executable<'_>>, String> {
    let (owner, map) = Owner::checked(input, &[]).map_err(|error| error.to_string())?;
    match owner {
        Owner::Choose | Owner::If => Branch::admit(owner, input, map)
            .map(|branch| Some(Executable::Branch(branch)))
            .map_err(|error| error.to_string()),
        _ => decode_action(owner, input).map(|action| action.map(Executable::Action)),
    }
}

fn decode_action(owner: Owner, input: &Value) -> Result<Option<Action>, String> {
    let action = match owner {
        Owner::Choose | Owner::If => unreachable!("branches must pass shared admission"),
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
        Owner::Delay => decode(input).map(Action::Delay),
        Owner::Device | Owner::SetConversationResponse => {
            Err("selected script action has no native executor".into())
        }
        Owner::Event => decode(input).map(Action::Event),
        Owner::Parallel => decode(input).map(Action::Parallel),
        Owner::Repeat => decode(input).map(Action::Repeat),
        Owner::Scene => decode(input).map(Action::Scene),
        Owner::Sequence => decode(input).map(Action::Sequence),
        Owner::Service => decode(input).map(Action::Service),
        Owner::Stop => decode(input).map(Action::Stop),
        Owner::Variables => decode(input).map(Action::Variables),
        Owner::WaitForTrigger => decode(input).map(Action::WaitForTrigger),
        Owner::WaitTemplate => decode(input).map(Action::WaitTemplate),
    }?;
    Ok(Some(action))
}

#[cfg(test)]
mod tests;
