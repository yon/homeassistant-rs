//! Checked configuration and diagnostics, before conversion to executable conditions.

use ha_core::draft_input::{DraftInput, DraftObject};
use serde::{Serialize, Serializer};
use serde_json::Value;
use thiserror::Error;

mod budget;
mod model;
mod parse;
pub mod scalar;

pub use budget::check_draft_depth;
use model::{projected_list, Checked};
use parse::Parser;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Schema {
    Condition,
    Conditions,
    ConditionAction,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(untagged)]
pub enum PathPart {
    Key(String),
    Index(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueCode {
    Coerce,
    NoMatch,
    Required,
    ExtraKeysNotAllowed,
    Type,
    Exclusive,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Issue {
    pub path: Vec<PathPart>,
    pub message: String,
    pub code: Option<IssueCode>,
}

impl Issue {
    /// Describe an unexpected draft key using suggestions from its owning schema.
    pub fn extra_key<'a>(
        parent: &[PathPart],
        key: &str,
        allowed: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let mut path = parent.to_vec();
        path.push(PathPart::Key(key.into()));
        let key_chars: Vec<_> = key.chars().collect();
        let mut candidates: Vec<_> = allowed
            .into_iter()
            // Both draft schemas remove the frontend-only note from their suggestions.
            .filter(|name| *name != key && *name != "note")
            .filter_map(|name| {
                let name_chars: Vec<_> = name.chars().collect();
                let size = key_chars.len() + name_chars.len();
                // Stock uses a 0.7 cutoff; reject lengths that cannot reach it.
                if 20 * key_chars.len().min(name_chars.len()) < 7 * size {
                    return None;
                }
                let matched = matching_chars(&name_chars, &key_chars);
                (20 * matched >= 7 * size).then_some((name, matched, size))
            })
            .collect();
        candidates.sort_unstable_by(
            |(left, left_hits, left_size), (right, right_hits, right_size)| {
                (right_hits * left_size)
                    .cmp(&(left_hits * right_size))
                    .then_with(|| right.cmp(left))
            },
        );
        let names: Vec<_> = candidates
            .into_iter()
            .take(3)
            .map(|(name, _, _)| format!("'{name}'"))
            .collect();
        let mut message = String::from("not a valid option");
        if let Some((last, rest)) = names.split_last() {
            message.push_str(", did you mean ");
            if !rest.is_empty() {
                message.push_str(&rest.join(", "));
                message.push_str(" or ");
            }
            message.push_str(last);
            message.push('?');
        }
        Self {
            path,
            message,
            code: Some(IssueCode::ExtraKeysNotAllowed),
        }
    }
}

// Stock measures matching blocks, choosing the earliest longest block and then
// looking to either side. The schema keys are short, and the length check bounds
// the input before it reaches this comparison.
fn matching_chars(allowed: &[char], input: &[char]) -> usize {
    let mut best = (0, 0, 0);
    for a in 0..allowed.len() {
        for b in 0..input.len() {
            let len = allowed[a..]
                .iter()
                .zip(&input[b..])
                .take_while(|(a, b)| a == b)
                .count();
            if len > best.2 {
                best = (a, b, len);
            }
        }
    }
    let (a, b, len) = best;
    if len == 0 {
        return 0;
    }
    len + matching_chars(&allowed[..a], &input[..b])
        + matching_chars(&allowed[a + len..], &input[b + len..])
}

/// The first source location whose validation the draft checker could not complete.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct UnsupportedReason {
    pub path: Vec<PathPart>,
    pub feature: String,
}

#[derive(Debug, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("Invalid condition configuration: {0:?}")]
    Invalid(Vec<Issue>),
    #[error("Unsupported condition configuration at {path:?}: {feature}")]
    Unsupported {
        path: Vec<PathPart>,
        feature: String,
    },
    /// Known issues in source order. Other issues may exist in the unchecked draft.
    #[error("Incomplete condition validation: {issues:?}; unsupported: {unsupported:?}")]
    PartialInvalid {
        issues: Vec<Issue>,
        unsupported: UnsupportedReason,
    },
}

impl ConfigError {
    /// Combine failures in validation order, keeping every known issue and the
    /// first reason validation is incomplete.
    pub fn followed_by(self, next: Self) -> Self {
        let (mut issues, unsupported) = self.into_parts();
        let (next_issues, next_unsupported) = next.into_parts();
        issues.extend(next_issues);
        match unsupported.or(next_unsupported) {
            Some(UnsupportedReason { path, feature }) if issues.is_empty() => {
                Self::Unsupported { path, feature }
            }
            Some(unsupported) => Self::PartialInvalid {
                issues,
                unsupported,
            },
            None => Self::Invalid(issues),
        }
    }

    fn into_parts(self) -> (Vec<Issue>, Option<UnsupportedReason>) {
        match self {
            Self::Invalid(issues) => (issues, None),
            Self::Unsupported { path, feature } => {
                (Vec::new(), Some(UnsupportedReason { path, feature }))
            }
            Self::PartialInvalid {
                issues,
                unsupported,
            } => (issues, Some(unsupported)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TemplateSource {
    pub path: Vec<PathPart>,
    pub source: String,
}

#[derive(Debug, Serialize)]
pub struct Report<T = Value> {
    pub value: T,
    pub templates: Vec<TemplateSource>,
}

/// Ordered external projection of a checked draft, without an intermediate JSON map.
#[derive(Debug, Serialize)]
#[serde(untagged)]
pub enum Projection {
    Literal(Value),
    Sequence(Vec<Projection>),
    Object(DraftObject<Projection>),
    Custom(DraftObject),
}

#[derive(Debug)]
enum CheckedInput {
    Single(Checked),
    List(Vec<Checked>),
}

#[derive(Debug)]
pub struct Normalized(CheckedInput);

impl Normalized {
    /// Project a checked condition for callers that compare JSON contents.
    pub fn report_at(&self, path: &[PathPart]) -> Report {
        let ordered = self.ordered_report_at(path);
        Report {
            value: serde_json::to_value(ordered.value).expect("a draft projection is JSON"),
            templates: ordered.templates,
        }
    }

    /// Project a checked condition for a caller that will serialize it directly.
    pub fn ordered_report_at(&self, path: &[PathPart]) -> Report<Projection> {
        let mut templates = Vec::new();
        let value = match &self.0 {
            CheckedInput::Single(condition) => condition.project(path, &mut templates),
            CheckedInput::List(conditions) => projected_list(conditions, path, &mut templates),
        };
        Report { value, templates }
    }
}

impl Serialize for Normalized {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.ordered_report_at(&[]).serialize(serializer)
    }
}

/// Validate the supplied form without evaluating templates or conditions.
pub fn normalize(schema: Schema, input: &DraftInput) -> Result<Normalized, ConfigError> {
    normalize_at(schema, input, &[])
}

/// Validate a condition nested inside a caller's configuration.
pub fn normalize_at(
    schema: Schema,
    input: &DraftInput,
    path: &[PathPart],
) -> Result<Normalized, ConfigError> {
    check_draft_depth(input, path)?;
    check(schema, input, path).map(Normalized)
}

fn check(
    schema: Schema,
    input: &DraftInput,
    path: &[PathPart],
) -> Result<CheckedInput, ConfigError> {
    let mut parser = Parser::new();
    let parsed = match schema {
        Schema::Condition | Schema::ConditionAction => parser
            .single(input, path, matches!(schema, Schema::ConditionAction))
            .map(CheckedInput::Single),
        Schema::Conditions => Some(CheckedInput::List(parser.list(input, path))),
    };
    let issues: Vec<Issue> = parser.errors.into_iter().map(Issue::from).collect();
    match (issues.is_empty(), parser.unsupported) {
        (false, Some(unsupported)) => {
            return Err(ConfigError::Invalid(issues).followed_by(unsupported));
        }
        (false, None) => return Err(ConfigError::Invalid(issues)),
        (true, Some(unsupported)) => return Err(unsupported),
        (true, None) => {}
    }
    parsed.ok_or_else(|| ConfigError::Unsupported {
        path: path.to_vec(),
        feature: "condition parser produced no form".into(),
    })
}

#[cfg(test)]
mod tests;
