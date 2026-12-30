//! Checked condition configuration in a script sequence.

use ha_automation::condition::config::{
    self, ConfigError, Issue, IssueCode, Normalized, PathPart, Report, Schema,
};
use ha_template::TemplateEngine;
use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};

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

struct SelectedAction<'a> {
    owner: Owner,
    map: &'a Map<String, Value>,
    keys: &'static [&'static str],
    options: Option<&'static [&'static str]>,
}

impl Owner {
    fn select<'a>(input: &'a Value, path: &[PathPart]) -> Result<SelectedAction<'a>, ConfigError> {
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
        Ok(SelectedAction {
            owner,
            map,
            keys,
            options,
        })
    }
}

impl SelectedAction<'_> {
    fn extra_key(&self, path: &[PathPart], name: &str) -> Option<Issue> {
        let options = self.options?;
        let allowed = || {
            BASE_OPTIONS
                .into_iter()
                .chain(self.keys.iter().chain(options).copied())
        };
        (!allowed().any(|key| key == name)).then(|| Issue::extra_key(path, name, allowed()))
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
            key(path, "service name"),
            "two or more values in the same group of exclusion 'service name'",
            Some(IssueCode::Exclusive),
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
///
/// Diagnostics within an `if` action follow the input mapping's key order.
pub fn normalize_script(input: &Value) -> Result<NormalizedScript, ConfigError> {
    sequence(input, &[]).map(NormalizedScript)
}

fn sequence(input: &Value, path: &[PathPart]) -> Result<Vec<CheckedAction>, ConfigError> {
    match input {
        Value::Null => Ok(Vec::new()),
        Value::Array(items) => {
            let mut actions = Ok(Vec::new());
            for (idx, item) in items.iter().enumerate() {
                let action = checked_action(item, &at(path, PathPart::Index(idx)));
                actions = combine(actions, action, |mut actions, action| {
                    actions.push(action);
                    actions
                });
            }
            actions
        }
        item => checked_action(item, path).map(|item| vec![item]),
    }
}

fn combine<A, B, T>(
    first: Result<A, ConfigError>,
    second: Result<B, ConfigError>,
    checked: impl FnOnce(A, B) -> T,
) -> Result<T, ConfigError> {
    use ConfigError::Invalid;
    match (first, second) {
        (Ok(first), Ok(second)) => Ok(checked(first, second)),
        (Err(Invalid(mut first)), Err(Invalid(second))) => {
            first.extend(second);
            Err(Invalid(first))
        }
        // An unsupported step cannot hide invalid configuration in another step.
        (Err(error @ Invalid(_)), _) | (_, Err(error @ Invalid(_))) => Err(error),
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

fn checked_action(input: &Value, path: &[PathPart]) -> Result<CheckedAction, ConfigError> {
    let selected = Owner::select(input, path)?;
    match selected.owner {
        Owner::Condition => Ok(CheckedAction::Condition(config::normalize_at(
            Schema::ConditionAction,
            input,
            path,
        )?)),
        Owner::If => checked_if(&selected, path),
        _ => {
            let issues: Vec<_> = selected
                .map
                .keys()
                .filter_map(|name| selected.extra_key(path, name))
                .collect();
            if !issues.is_empty() {
                return Err(ConfigError::Invalid(issues));
            }
            Err(ConfigError::Unsupported {
                path: path.to_vec(),
                feature: "script action schema outside condition validation".into(),
            })
        }
    }
}

fn checked_if(
    selected: &SelectedAction<'_>,
    path: &[PathPart],
) -> Result<CheckedAction, ConfigError> {
    let missing = |name| {
        invalid(
            key(path, name),
            "required key not provided",
            Some(IssueCode::Required),
        )
    };
    let mut conditions = None;
    let mut then = None;
    let mut otherwise = None;
    let mut checks = Ok(());
    for (name, input) in selected.map {
        let field = match name.as_str() {
            "if" => config::normalize_at(Schema::Conditions, input, &key(path, name))
                .map(|value| conditions = Some(value)),
            "then" => sequence(input, &key(path, name)).map(|value| then = Some(value)),
            "else" => sequence(input, &key(path, name)).map(|value| otherwise = Some(value)),
            name if BASE_OPTIONS.contains(&name) => Err(ConfigError::Unsupported {
                path: key(path, name),
                feature: "options on script if action".into(),
            }),
            name => match selected.extra_key(path, name) {
                Some(issue) => Err(ConfigError::Invalid(vec![issue])),
                None => Ok(()),
            },
        };
        checks = combine(checks, field, |(), ()| ());
    }
    if !selected.map.contains_key("then") {
        checks = combine(checks, Err(missing("then")), |(), ()| ());
    }
    checks?;
    Ok(CheckedAction::If {
        conditions: conditions.ok_or_else(|| missing("if"))?,
        then: then.ok_or_else(|| missing("then"))?,
        otherwise,
    })
}

#[cfg(test)]
mod tests;
