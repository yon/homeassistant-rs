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
    Logical(Logic, Vec<Checked>, FieldOrder),
    State(CheckedState),
    Template(String, FieldOrder),
    Custom(DraftObject),
}

#[derive(Debug, Clone, Copy)]
enum Field {
    Condition,
    Content,
    Alias,
    Enabled,
}

impl Field {
    fn header(name: &str) -> Option<Self> {
        match name {
            "condition" => Some(Self::Condition),
            "alias" => Some(Self::Alias),
            "enabled" => Some(Self::Enabled),
            _ => None,
        }
    }
}

/// The order in which a checked template or logical form projects its fields.
#[derive(Debug)]
pub(super) struct FieldOrder(Vec<Field>);

impl FieldOrder {
    fn explicit(input: &DraftObject, content: &str) -> Self {
        Self(
            input
                .iter()
                .filter_map(|(name, _)| {
                    if name == content {
                        Some(Field::Content)
                    } else {
                        Field::header(name)
                    }
                })
                .collect(),
        )
    }

    fn logical_shorthand(input: &DraftObject) -> Self {
        // Stock rewrites the two structural fields first, then the options.
        Self(
            [Field::Condition, Field::Content]
                .into_iter()
                .chain(
                    input
                        .iter()
                        .filter_map(|(name, _)| match Field::header(name) {
                            field @ Some(Field::Alias | Field::Enabled) => field,
                            _ => None,
                        }),
                )
                .collect(),
        )
    }

    fn template_action(input: &DraftObject) -> Self {
        // Stock rewrites the condition in place and appends value_template.
        Self(
            input
                .iter()
                .filter_map(|(name, _)| Field::header(name))
                .chain([Field::Content])
                .collect(),
        )
    }

    fn project(
        &self,
        condition: &str,
        content_name: &str,
        mut content: impl FnMut(&mut Vec<TemplateSource>) -> Projection,
        options: &Options,
        path: &[PathPart],
        templates: &mut Vec<TemplateSource>,
    ) -> Projection {
        Projection::Object(
            self.0
                .iter()
                .filter_map(|field| {
                    let (name, value) = match field {
                        Field::Alias => {
                            ("alias", Projection::Literal(json!(options.alias.as_ref()?)))
                        }
                        Field::Condition => ("condition", Projection::Literal(json!(condition))),
                        Field::Content => (content_name, content(templates)),
                        Field::Enabled => (
                            "enabled",
                            options.enabled.as_ref()?.project(path, templates),
                        ),
                    };
                    Some((name.into(), value))
                })
                .collect(),
        )
    }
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

impl Enabled {
    fn project(&self, path: &[PathPart], templates: &mut Vec<TemplateSource>) -> Projection {
        match self {
            Self::Literal(value) => Projection::Literal(json!(value)),
            Self::Template(source) => marked_template("enabled", source, path, templates),
        }
    }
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
    pub(super) fn logical(
        op: Logic,
        children: Vec<Self>,
        options: Options,
        input: &DraftObject,
        explicit: bool,
    ) -> Self {
        let fields = if explicit {
            FieldOrder::explicit(input, "conditions")
        } else {
            FieldOrder::logical_shorthand(input)
        };
        Self {
            kind: Kind::Logical(op, children, fields),
            options,
        }
    }

    pub(super) fn template(
        source: String,
        options: Options,
        input: &DraftObject,
        source_key: &str,
    ) -> Self {
        let fields = if source_key == "condition" {
            FieldOrder::template_action(input)
        } else {
            FieldOrder::explicit(input, source_key)
        };
        Self {
            kind: Kind::Template(source, fields),
            options,
        }
    }

    pub(super) fn bare_template(source: String) -> Self {
        Self {
            kind: Kind::Template(source, FieldOrder(vec![Field::Content, Field::Condition])),
            options: Options::default(),
        }
    }

    pub(super) fn project(
        &self,
        path: &[PathPart],
        templates: &mut Vec<TemplateSource>,
    ) -> Projection {
        use Projection::Literal;
        let mut value = match &self.kind {
            Kind::Custom(data) => return Projection::Custom(data.clone()),
            Kind::Logical(op, children, fields) => {
                let mut child_path = path.to_vec();
                child_path.push(PathPart::Key("conditions".into()));
                return fields.project(
                    op.name(),
                    "conditions",
                    |templates| projected_list(children, &child_path, templates),
                    &self.options,
                    path,
                    templates,
                );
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
            Kind::Template(source, fields) => {
                return fields.project(
                    "template",
                    "value_template",
                    |templates| marked_template("value_template", source, path, templates),
                    &self.options,
                    path,
                    templates,
                );
            }
        };
        if let Some(alias) = &self.options.alias {
            value.insert("alias".into(), Literal(json!(alias)));
        }
        if let Some(enabled) = &self.options.enabled {
            value.insert("enabled".into(), enabled.project(path, templates));
        }
        Projection::Object(value)
    }
}
