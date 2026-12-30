//! Checked configuration and diagnostics, before conversion to executable conditions.

use serde::{Serialize, Serializer};
use serde_json::Value;
use thiserror::Error;

mod model;
mod parse;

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
    /// Describe an unexpected key using the accepted keys of its owning schema.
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
            .filter(|name| *name != key)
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

#[derive(Debug, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("Invalid condition configuration: {0:?}")]
    Invalid(Vec<Issue>),
    #[error("Unsupported condition configuration at {path:?}: {feature}")]
    Unsupported {
        path: Vec<PathPart>,
        feature: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TemplateSource {
    pub path: Vec<PathPart>,
    pub source: String,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub value: Value,
    pub templates: Vec<TemplateSource>,
}

#[derive(Debug)]
enum CheckedInput {
    Single(Checked),
    List(Vec<Checked>),
}

#[derive(Debug)]
pub struct Normalized(CheckedInput);

impl Normalized {
    /// Project a checked condition to its external representation.
    pub fn report_at(&self, path: &[PathPart]) -> Report {
        let mut report = Report {
            value: Value::Null,
            templates: Vec::new(),
        };
        report.value = match &self.0 {
            CheckedInput::Single(condition) => condition.project(path, &mut report),
            CheckedInput::List(conditions) => projected_list(conditions, path, &mut report),
        };
        report
    }
}

impl Serialize for Normalized {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.report_at(&[]).serialize(serializer)
    }
}

/// Validate the supplied form without evaluating templates or conditions.
pub fn normalize(schema: Schema, input: &Value) -> Result<Normalized, ConfigError> {
    normalize_at(schema, input, &[])
}

/// Validate a condition nested inside a caller's configuration.
pub fn normalize_at(
    schema: Schema,
    input: &Value,
    path: &[PathPart],
) -> Result<Normalized, ConfigError> {
    check(schema, input, path).map(Normalized)
}

fn check(schema: Schema, input: &Value, path: &[PathPart]) -> Result<CheckedInput, ConfigError> {
    let mut parser = Parser::new();
    let parsed = match schema {
        Schema::Condition | Schema::ConditionAction => parser
            .single(input, path, matches!(schema, Schema::ConditionAction))
            .map(CheckedInput::Single),
        Schema::Conditions => Some(CheckedInput::List(parser.list(input, path))),
    };
    // An unsupported child cannot make errors owned by other fields disappear.
    if !parser.errors.is_empty() {
        return Err(ConfigError::Invalid(parser.errors));
    }
    if let Some(unsupported) = parser.unsupported {
        return Err(unsupported);
    }
    parsed.ok_or_else(|| ConfigError::Unsupported {
        path: path.to_vec(),
        feature: "condition parser produced no form".into(),
    })
}

#[cfg(test)]
mod tests;
