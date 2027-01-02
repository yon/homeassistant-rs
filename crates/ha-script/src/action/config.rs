//! Checked condition configuration in a script sequence.

use ha_automation::condition::config::{
    self, ConfigError, Issue, IssueCode, Normalized, PathPart, Projection, Report, Schema,
    TemplateSource,
};
use ha_core::draft_input::{DraftInput, DraftKind, DraftObject};
use ha_core::entity_config::entity_id_or_uuid;
use ha_template::{validate_draft, DraftValidationError, TemplateEngine};
use serde::{Serialize, Serializer};

mod options;

use options::CheckedOption;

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
    map: &'a DraftObject,
    keys: &'static [&'static str],
    options: Option<&'static [&'static str]>,
}

impl Owner {
    fn select<'a>(
        input: &'a DraftInput,
        path: &[PathPart],
    ) -> Result<SelectedAction<'a>, ConfigError> {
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
            .find(|(_, keys, _)| keys.iter().any(|name| map.contains_key(name)))
            .ok_or_else(|| invalid(path.to_vec(), "Unable to determine action", None))?;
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
            options::NAMES
                .into_iter()
                .chain(self.keys.iter().chain(options).copied().filter(|&key| {
                    // The service schema sees the action key after the legacy rename.
                    !matches!(self.owner, Owner::Service) || key != "service"
                }))
        };
        (!allowed().any(|key| key == name)).then(|| Issue::extra_key(path, name, allowed()))
    }

    fn check_extra(&self, path: &[PathPart], name: &str) -> Result<(), ConfigError> {
        match self.extra_key(path, name) {
            Some(issue) => Err(ConfigError::Invalid(vec![issue])),
            None => Ok(()),
        }
    }
}

fn checked_service(
    selected: &SelectedAction<'_>,
    path: &[PathPart],
) -> Result<CheckedAction, ConfigError> {
    let legacy = selected.map.get("service");
    if legacy.is_some() && selected.map.contains_key("action") {
        return Err(invalid(
            path.to_vec(),
            "Cannot specify both 'service' and 'action'. Please use 'action' only.",
            None,
        ));
    }
    // Stock removes `service` and appends its value as `action` before the
    // schema checks independent fields or the exclusion group.
    let fields = selected
        .map
        .iter()
        .map(|(name, value)| (name.as_str(), value))
        .filter(|&(name, _)| name != "service")
        .chain(legacy.map(|value| ("action", value)));
    let mut checks = Ok(());
    for (name, input) in fields {
        let field = match name {
            "action" | "service_template" => {
                let original_name = if name == "action" && legacy.is_some() {
                    "service"
                } else {
                    name
                };
                check_service_name(input).map_err(|error| match error {
                    DraftValidationError::Compiler(message) => {
                        invalid(key(path, original_name), &message, None)
                    }
                    DraftValidationError::Invalid(message) => {
                        invalid(key(path, name), &message, None)
                    }
                    DraftValidationError::Unsupported(feature) => ConfigError::Unsupported {
                        path: key(path, original_name),
                        feature,
                    },
                })
            }
            _ => check_unprojected_field(selected, path, name, input),
        };
        checks = combine(checks, field, |(), ()| ());
    }
    if selected.map.contains_key("service_template")
        && (legacy.is_some() || selected.map.contains_key("action"))
    {
        let group = invalid(
            key(path, "service name"),
            "two or more values in the same group of exclusion 'service name'",
            Some(IssueCode::Exclusive),
        );
        checks = combine(checks, Err(group), |(), ()| ());
    }
    checks?;
    Err(unsupported_action(path))
}

fn check_service_name(input: &DraftInput) -> Result<(), DraftValidationError> {
    let name =
        options::string(input).map_err(|message| DraftValidationError::Invalid(message.into()))?;
    if entity_id_or_uuid(input).is_ok_and(|reference| reference.is_entity_id()) {
        return Ok(());
    }
    if TemplateEngine::is_template(&name) {
        // Only a known rejection of the dynamic alternative exposes the
        // earlier service-format error. Neither alternative certifies a call.
        match validate_draft(name.trim()) {
            Ok(()) => {
                return Err(DraftValidationError::Unsupported(
                    "templated script service names".into(),
                ));
            }
            Err(
                error @ (DraftValidationError::Compiler(_) | DraftValidationError::Unsupported(_)),
            ) => {
                return Err(error);
            }
            Err(DraftValidationError::Invalid(_)) => {}
        }
    }
    Err(DraftValidationError::Invalid(format!(
        "Service {name} does not match format <domain>.<name>"
    )))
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
enum IfField {
    Conditions(Normalized),
    Then(Vec<CheckedAction>),
    Else(Vec<CheckedAction>),
    Option(CheckedOption),
}

#[derive(Debug)]
enum CheckedAction {
    Condition(Normalized),
    If(Vec<IfField>),
}

#[derive(Debug)]
pub struct NormalizedScript(Vec<CheckedAction>);

impl Serialize for NormalizedScript {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut templates = Vec::new();
        let value = project_sequence(&self.0, &[], &mut templates);
        Report { value, templates }.serialize(serializer)
    }
}

fn project_sequence(
    actions: &[CheckedAction],
    path: &[PathPart],
    templates: &mut Vec<TemplateSource>,
) -> Projection {
    Projection::Sequence(
        actions
            .iter()
            .enumerate()
            .map(|(idx, action)| {
                let path = at(path, PathPart::Index(idx));
                match action {
                    CheckedAction::Condition(condition) => {
                        project_condition(condition, &path, templates)
                    }
                    CheckedAction::If(fields) => Projection::Object(
                        fields
                            .iter()
                            .map(|field| {
                                let (name, value) = project_if_field(field, &path, templates);
                                (name.into(), value)
                            })
                            .collect(),
                    ),
                }
            })
            .collect(),
    )
}

fn project_if_field(
    field: &IfField,
    path: &[PathPart],
    templates: &mut Vec<TemplateSource>,
) -> (&'static str, Projection) {
    match field {
        IfField::Conditions(value) => ("if", project_condition(value, &key(path, "if"), templates)),
        IfField::Else(value) => (
            "else",
            project_sequence(value, &key(path, "else"), templates),
        ),
        IfField::Option(option) => option.project(path, templates),
        IfField::Then(value) => (
            "then",
            project_sequence(value, &key(path, "then"), templates),
        ),
    }
}

fn project_condition(
    condition: &Normalized,
    path: &[PathPart],
    templates: &mut Vec<TemplateSource>,
) -> Projection {
    let mut report = condition.ordered_report_at(path);
    templates.append(&mut report.templates);
    report.value
}

/// Validate script condition actions, including conditions nested inside `if`.
///
/// Diagnostics within an `if` action follow the input mapping's key order.
pub fn normalize_script(input: &DraftInput) -> Result<NormalizedScript, ConfigError> {
    config::check_draft_depth(input, &[])?;
    sequence(input, &[]).map(NormalizedScript)
}

fn sequence(input: &DraftInput, path: &[PathPart]) -> Result<Vec<CheckedAction>, ConfigError> {
    match input.kind() {
        DraftKind::Array(items) => {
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
        DraftKind::Null => Ok(Vec::new()),
        _ => checked_action(input, path).map(|item| vec![item]),
    }
}

fn combine<A, B, T>(
    first: Result<A, ConfigError>,
    second: Result<B, ConfigError>,
    checked: impl FnOnce(A, B) -> T,
) -> Result<T, ConfigError> {
    match (first, second) {
        (Ok(first), Ok(second)) => Ok(checked(first, second)),
        (Err(first), Err(second)) => Err(first.followed_by(second)),
        (Err(error), _) | (_, Err(error)) => Err(error),
    }
}

fn checked_action(input: &DraftInput, path: &[PathPart]) -> Result<CheckedAction, ConfigError> {
    let selected = Owner::select(input, path)?;
    match selected.owner {
        Owner::Condition => Ok(CheckedAction::Condition(config::normalize_at(
            Schema::ConditionAction,
            input,
            path,
        )?)),
        Owner::If => checked_if(&selected, path),
        Owner::Service => checked_service(&selected, path),
        _ => {
            let mut checks = Ok(());
            for (name, input) in selected.map.iter() {
                let field = check_unprojected_field(&selected, path, name, input);
                checks = combine(checks, field, |(), ()| ());
            }
            checks?;
            Err(unsupported_action(path))
        }
    }
}

fn check_unprojected_field(
    selected: &SelectedAction<'_>,
    path: &[PathPart],
    name: &str,
    input: &DraftInput,
) -> Result<(), ConfigError> {
    if let Some(option) = options::check(name, input, path) {
        return option.map(|_| ());
    }
    selected.check_extra(path, name)?;
    if matches!(selected.owner, Owner::Delay) && name == "delay" && proven_delay_seconds(input) {
        return Ok(());
    }
    // An allowed key can still have a value we have not checked.
    Err(unsupported_action(path))
}

fn proven_delay_seconds(input: &DraftInput) -> bool {
    let DraftKind::Number(value) = input.kind() else {
        return false;
    };
    // Stock converts numeric seconds to a float, then to a nonnegative timedelta.
    // Its first out-of-range day is one billion. The preceding f64 is over a
    // microsecond away, so rounding cannot push an in-range value across it.
    const FIRST_OUT_OF_RANGE_SECONDS: f64 = 1_000_000_000.0 * 86_400.0;
    value
        .as_f64()
        .is_some_and(|seconds| (0.0..FIRST_OUT_OF_RANGE_SECONDS).contains(&seconds))
}

fn unsupported_action(path: &[PathPart]) -> ConfigError {
    ConfigError::Unsupported {
        path: path.to_vec(),
        feature: "script action schema outside condition validation".into(),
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
    let mut fields = Ok(Vec::new());
    for (name, input) in selected.map.iter() {
        let field = match name.as_str() {
            "if" => config::normalize_at(Schema::Conditions, input, &key(path, name))
                .map(|value| Some(IfField::Conditions(value))),
            "then" => sequence(input, &key(path, name)).map(|value| Some(IfField::Then(value))),
            "else" => sequence(input, &key(path, name)).map(|value| Some(IfField::Else(value))),
            name => match options::check(name, input, path) {
                Some(option) => option.map(|value| value.map(IfField::Option)),
                None => selected.check_extra(path, name).map(|()| None),
            },
        };
        fields = combine(fields, field, |mut fields, field| {
            fields.extend(field);
            fields
        });
    }
    // Owner selection guarantees `if` exists; missing `then` follows field errors.
    if !selected.map.contains_key("then") {
        fields = combine(fields, Err(missing("then")), |fields, ()| fields);
    }
    fields.map(CheckedAction::If)
}

#[cfg(test)]
mod tests;
