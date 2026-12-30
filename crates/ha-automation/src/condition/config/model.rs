use super::{ConfigError, PathPart, Report, TemplateSource};
use crate::condition::{Condition, DeviceCondition, StateCondition, TemplateCondition};
use crate::trigger::EntityIdSpec;
use serde_json::{json, Map, Value};

#[derive(Debug, Clone, Copy)]
pub(super) enum Logic {
    And,
    Or,
    Not,
}

impl Logic {
    pub(super) const KEYS: [(&'static str, Self); 3] =
        [("and", Self::And), ("or", Self::Or), ("not", Self::Not)];

    fn name(self) -> &'static str {
        match self {
            Self::And => "and",
            Self::Not => "not",
            Self::Or => "or",
        }
    }

    fn executable(self, mut children: Vec<Condition>) -> Option<Condition> {
        match self {
            Self::And => Some(Condition::and(children)),
            Self::Not if children.len() == 1 => children.pop().map(Condition::not),
            Self::Not => None,
            Self::Or => Some(Condition::or(children)),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Options {
    pub(super) alias: Option<String>,
    pub(super) enabled: Option<Enabled>,
}

#[derive(Debug)]
pub(super) enum Enabled {
    Literal(bool),
    Template(String),
}

#[derive(Debug)]
pub(super) enum MatchMode {
    All,
    Any,
}

#[derive(Debug)]
pub(super) struct CheckedState {
    pub(super) state: StateCondition,
    pub(super) mode: MatchMode,
    pub(super) unresolved_registry_ids: bool,
    pub(super) explicit_regex: bool,
}

#[derive(Debug)]
pub(super) enum Kind {
    Logical(Logic, Vec<Checked>),
    State(CheckedState),
    Template(String),
    Custom(String, Map<String, Value>),
    Device(DeviceCondition),
    Legacy(Box<Condition>),
}

#[derive(Debug)]
pub(super) struct Checked {
    pub(super) kind: Kind,
    pub(super) options: Options,
    pub(super) source: Vec<PathPart>,
}

fn marked_template(name: &str, source: &str, path: &[PathPart], report: &mut Report) -> Value {
    let mut path = path.to_vec();
    path.push(PathPart::Key(name.into()));
    report.templates.push(TemplateSource {
        path,
        source: source.into(),
    });
    json!(source)
}

pub(super) fn projected_list(
    children: &[Checked],
    path: &[PathPart],
    report: &mut Report,
) -> Value {
    Value::Array(
        children
            .iter()
            .enumerate()
            .map(|(index, child)| {
                let mut path = path.to_vec();
                path.push(PathPart::Index(index));
                child.project(&path, report)
            })
            .collect(),
    )
}

impl Checked {
    pub(super) fn project(&self, path: &[PathPart], report: &mut Report) -> Value {
        let mut value = match &self.kind {
            Kind::Custom(name, data) => {
                let mut data = data.clone();
                data.insert("condition".into(), json!(name));
                return Value::Object(data);
            }
            Kind::Device(device) => {
                let mut value = json!(device);
                value["condition"] = json!("device");
                value
            }
            Kind::Legacy(condition) => json!(condition),
            Kind::Logical(op, children) => {
                let mut child_path = path.to_vec();
                child_path.push(PathPart::Key("conditions".into()));
                json!({"condition": op.name(), "conditions": projected_list(children, &child_path, report)})
            }
            Kind::State(spec) => {
                let mut value = json!({"condition":"state", "entity_id":spec.state.entity_id.ids(), "state":spec.state.state,
                    "match": match spec.mode { MatchMode::All => "all", MatchMode::Any => "any" }});
                if let Some(attribute) = &spec.state.attribute {
                    value["attribute"] = json!(attribute);
                }
                if spec.explicit_regex {
                    value["match_regex"] = json!(spec.state.match_regex);
                }
                value
            }
            Kind::Template(source) => {
                json!({"condition":"template", "value_template":marked_template("value_template",source,path,report)})
            }
        };
        if let Some(alias) = &self.options.alias {
            value["alias"] = json!(alias);
        }
        if let Some(enabled) = &self.options.enabled {
            value["enabled"] = match enabled {
                Enabled::Literal(value) => json!(value),
                Enabled::Template(source) => marked_template("enabled", source, path, report),
            };
        }
        value
    }

    pub(super) fn executable(self, action: bool) -> Result<super::Executable, ConfigError> {
        let unsupported = |feature: &str| ConfigError::Unsupported {
            path: self.source.clone(),
            feature: feature.into(),
        };
        let enabled = match self.options.enabled {
            Some(Enabled::Literal(false)) if action => false,
            Some(Enabled::Literal(false)) => {
                return Err(unsupported("disabled condition outside a script action"))
            }
            Some(Enabled::Template(_)) => {
                return Err(unsupported("templated condition availability"))
            }
            _ => true,
        };
        let condition = match self.kind {
            Kind::Custom(_, _) => return Err(unsupported("custom condition executor")),
            Kind::Device(device) => Condition::Device(device),
            Kind::Legacy(condition) => *condition,
            Kind::Logical(op, children) => {
                let children = children
                    .into_iter()
                    .map(|child| child.executable(false).map(|item| item.condition))
                    .collect::<Result<Vec<_>, _>>()?;
                op.executable(children)
                    .ok_or_else(|| unsupported("negation with a child count other than one"))?
            }
            Kind::State(spec) => {
                if matches!(spec.mode, MatchMode::Any) || spec.unresolved_registry_ids {
                    return Err(unsupported(
                        "state match mode or unresolved registry reference",
                    ));
                }
                Condition::State(spec.state)
            }
            Kind::Template(value_template) => {
                Condition::Template(TemplateCondition { value_template })
            }
        };
        Ok(super::Executable {
            condition,
            alias: self.options.alias,
            enabled,
        })
    }
}

pub(super) fn entity_spec(ids: Vec<String>) -> EntityIdSpec {
    EntityIdSpec::List(ids)
}
