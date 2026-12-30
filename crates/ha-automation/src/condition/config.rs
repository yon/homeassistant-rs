//! Checked configuration and diagnostics, before conversion to executable conditions.

use crate::Condition;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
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
    Required,
    ExtraKeysNotAllowed,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Issue {
    pub path: Vec<PathPart>,
    pub message: String,
    pub code: Option<IssueCode>,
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
    check(schema, input, path, false).map(Normalized)
}

fn check(
    schema: Schema,
    input: &Value,
    path: &[PathPart],
    execution: bool,
) -> Result<CheckedInput, ConfigError> {
    let mut parser = Parser::new(execution);
    let parsed = match schema {
        Schema::Condition | Schema::ConditionAction => parser
            .single(input, path, matches!(schema, Schema::ConditionAction))
            .map(CheckedInput::Single),
        Schema::Conditions => Some(CheckedInput::List(parser.list(input, path))),
    };
    if let Some(unsupported) = parser.unsupported {
        return Err(unsupported);
    }
    if !parser.errors.is_empty() {
        return Err(ConfigError::Invalid(parser.errors));
    }
    parsed.ok_or_else(|| ConfigError::Unsupported {
        path: path.to_vec(),
        feature: "condition parser produced no form".into(),
    })
}

/// Checked condition ready for the existing native evaluator.
pub struct Executable {
    pub condition: Condition,
    pub alias: Option<String>,
    pub enabled: bool,
}

/// Validate a script's condition action before the executor can evaluate it.
pub fn executable_action(input: &Value) -> Result<Executable, ConfigError> {
    let CheckedInput::Single(condition) = check(Schema::ConditionAction, input, &[], true)? else {
        unreachable!("the condition-action schema has one root")
    };
    condition.executable(true)
}

/// Decode an executable condition list at an automation or script boundary.
pub fn deserialize_conditions<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<Condition>, D::Error> {
    let input = Value::deserialize(deserializer)?;
    let CheckedInput::List(conditions) =
        check(Schema::Conditions, &input, &[], true).map_err(serde::de::Error::custom)?
    else {
        unreachable!("the conditions schema has a list root")
    };
    conditions
        .into_iter()
        .map(|condition| {
            condition
                .executable(false)
                .map(|executable| executable.condition)
                .map_err(serde::de::Error::custom)
        })
        .collect()
}

#[cfg(test)]
mod tests;
