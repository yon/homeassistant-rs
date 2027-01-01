use super::{PathPart, Projection, TemplateSource};
use crate::trigger::StateMatch;
use ha_core::draft_input::DraftObject;
use ha_core::entity_config::EntityReference;
use serde_json::json;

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

impl MatchMode {
    fn name(&self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Any => "any",
        }
    }
}

#[derive(Debug)]
pub(super) struct CheckedState {
    pub(super) entity_ids: Vec<EntityReference>,
    pub(super) state: StateMatch,
    pub(super) attribute: Option<String>,
    pub(super) mode: MatchMode,
}

#[derive(Debug)]
pub(super) enum Kind {
    Logical(Logic, Vec<Checked>),
    State(CheckedState),
    Template(String),
    Custom(DraftObject),
}

#[derive(Debug)]
pub(super) struct Checked {
    pub(super) kind: Kind,
    pub(super) options: Options,
}

fn marked_template(
    name: &str,
    source: &str,
    path: &[PathPart],
    templates: &mut Vec<TemplateSource>,
) -> Projection {
    let mut path = path.to_vec();
    path.push(PathPart::Key(name.into()));
    templates.push(TemplateSource {
        path,
        source: source.into(),
    });
    Projection::Literal(json!(source))
}

pub(super) fn projected_list(
    children: &[Checked],
    path: &[PathPart],
    templates: &mut Vec<TemplateSource>,
) -> Projection {
    Projection::Sequence(
        children
            .iter()
            .enumerate()
            .map(|(index, child)| {
                let mut path = path.to_vec();
                path.push(PathPart::Index(index));
                child.project(&path, templates)
            })
            .collect(),
    )
}

impl Checked {
    pub(super) fn project(
        &self,
        path: &[PathPart],
        templates: &mut Vec<TemplateSource>,
    ) -> Projection {
        use Projection::Literal;
        let mut value = match &self.kind {
            Kind::Custom(data) => return Projection::Custom(data.clone()),
            Kind::Logical(op, children) => {
                let mut child_path = path.to_vec();
                child_path.push(PathPart::Key("conditions".into()));
                DraftObject::from([
                    ("condition".into(), Literal(json!(op.name()))),
                    (
                        "conditions".into(),
                        projected_list(children, &child_path, templates),
                    ),
                ])
            }
            Kind::State(spec) => {
                let mut value = DraftObject::from([
                    ("condition".into(), Literal(json!("state"))),
                    ("entity_id".into(), Literal(json!(spec.entity_ids))),
                    ("state".into(), Literal(json!(spec.state))),
                    ("match".into(), Literal(json!(spec.mode.name()))),
                ]);
                if let Some(attribute) = &spec.attribute {
                    value.insert("attribute".into(), Literal(json!(attribute)));
                }
                value
            }
            Kind::Template(source) => DraftObject::from([
                ("condition".into(), Literal(json!("template"))),
                (
                    "value_template".into(),
                    marked_template("value_template", source, path, templates),
                ),
            ]),
        };
        if let Some(alias) = &self.options.alias {
            value.insert("alias".into(), Literal(json!(alias)));
        }
        if let Some(enabled) = &self.options.enabled {
            value.insert(
                "enabled".into(),
                match enabled {
                    Enabled::Literal(value) => Literal(json!(value)),
                    Enabled::Template(source) => {
                        marked_template("enabled", source, path, templates)
                    }
                },
            );
        }
        Projection::Object(value)
    }
}
