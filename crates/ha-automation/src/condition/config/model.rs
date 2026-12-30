use super::{PathPart, Report, TemplateSource};
use crate::trigger::StateMatch;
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
    pub(super) entity_ids: Vec<String>,
    pub(super) state: StateMatch,
    pub(super) attribute: Option<String>,
    pub(super) mode: MatchMode,
}

#[derive(Debug)]
pub(super) enum Kind {
    Logical(Logic, Vec<Checked>),
    State(CheckedState),
    Template(String),
    Custom(String, Map<String, Value>),
}

#[derive(Debug)]
pub(super) struct Checked {
    pub(super) kind: Kind,
    pub(super) options: Options,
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
            Kind::Logical(op, children) => {
                let mut child_path = path.to_vec();
                child_path.push(PathPart::Key("conditions".into()));
                json!({"condition": op.name(), "conditions": projected_list(children, &child_path, report)})
            }
            Kind::State(spec) => {
                let mut value = json!({"condition":"state", "entity_id":spec.entity_ids, "state":spec.state,
                    "match": match spec.mode { MatchMode::All => "all", MatchMode::Any => "any" }});
                if let Some(attribute) = &spec.attribute {
                    value["attribute"] = json!(attribute);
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
}
