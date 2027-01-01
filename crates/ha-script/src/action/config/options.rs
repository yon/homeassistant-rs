//! The base fields of a Home Assistant script action draft.

use super::{invalid, key};
use ha_automation::condition::config::{
    ConfigError, IssueCode, PathPart, Projection, TemplateSource,
};
use ha_core::draft_input::{DraftInput, DraftKind};
use ha_core::template_validation::python_whitespace;
use ha_template::{validate_draft, DraftValidationError};

pub(super) const NAMES: [&str; 4] = ["alias", "note", "continue_on_error", "enabled"];

#[derive(Debug)]
pub(super) enum CheckedOption {
    Alias(String),
    ContinueOnError(bool),
    Enabled(bool),
    EnabledTemplate(String),
}

impl CheckedOption {
    pub(super) fn project(
        &self,
        path: &[PathPart],
        templates: &mut Vec<TemplateSource>,
    ) -> (&'static str, Projection) {
        let (name, value) = match self {
            Self::Alias(value) => ("alias", value.as_str().into()),
            Self::ContinueOnError(value) => ("continue_on_error", (*value).into()),
            Self::Enabled(value) => ("enabled", (*value).into()),
            Self::EnabledTemplate(source) => {
                templates.push(TemplateSource {
                    path: key(path, "enabled"),
                    source: source.clone(),
                });
                ("enabled", source.as_str().into())
            }
        };
        (name, Projection::Literal(value))
    }
}

/// A recognized option owns its validation here, including a removed note.
pub(super) fn check(
    name: &str,
    input: &DraftInput,
    parent: &[PathPart],
) -> Option<Result<Option<CheckedOption>, ConfigError>> {
    let path = || key(parent, name);
    let result = match name {
        "alias" => string(input)
            .map(|value| Some(CheckedOption::Alias(value)))
            .map_err(|message| invalid(path(), message, None)),
        "continue_on_error" => boolean(input)
            .map(|value| Some(CheckedOption::ContinueOnError(value)))
            .map_err(|message| invalid(path(), &message, None)),
        "enabled" => enabled(input, path).map(Some),
        "note" if input.is_string() => Ok(None),
        "note" => Err(invalid(
            path(),
            "not a valid option",
            Some(IssueCode::ExtraKeysNotAllowed),
        )),
        _ => return None,
    };
    Some(result)
}

pub(super) fn string(input: &DraftInput) -> Result<String, &'static str> {
    match input.kind() {
        DraftKind::Array(_) | DraftKind::Object(_) => Err("value should be a string"),
        DraftKind::Null => Err("string value is None"),
        DraftKind::String(value) => Ok(value.to_owned()),
        _ => Ok(display(input)),
    }
}

fn boolean(input: &DraftInput) -> Result<bool, String> {
    let value = match input.kind() {
        DraftKind::Bool(value) => return Ok(value),
        DraftKind::Number(value) => return Ok(value.as_f64().is_some_and(|v| v != 0.0)),
        DraftKind::String(value) => {
            let normalized = value.trim_matches(python_whitespace).to_lowercase();
            match normalized.as_str() {
                "1" | "true" | "yes" | "on" | "enable" => return Ok(true),
                "0" | "false" | "no" | "off" | "disable" => return Ok(false),
                _ => normalized,
            }
        }
        _ => display(input),
    };
    Err(format!("invalid boolean value {value}"))
}

fn enabled(
    input: &DraftInput,
    path: impl FnOnce() -> Vec<PathPart>,
) -> Result<CheckedOption, ConfigError> {
    let boolean_error = match boolean(input) {
        Ok(value) => return Ok(CheckedOption::Enabled(value)),
        Err(message) => message,
    };
    if let Some(source) = input.as_str() {
        let source = source.trim_matches(python_whitespace);
        match validate_draft(source) {
            Ok(()) => return Ok(CheckedOption::EnabledTemplate(source.to_owned())),
            Err(DraftValidationError::Invalid(_)) => {}
            Err(DraftValidationError::Unsupported(feature)) => {
                return Err(ConfigError::Unsupported {
                    path: path(),
                    feature,
                });
            }
        }
    }
    Err(invalid(path(), &boolean_error, None))
}

// These error messages show the source value using Python's container display.
fn display(input: &DraftInput) -> String {
    match input.kind() {
        DraftKind::Array(values) => format!(
            "[{}]",
            values.iter().map(display).collect::<Vec<_>>().join(", ")
        ),
        DraftKind::Bool(value) => if value { "True" } else { "False" }.into(),
        DraftKind::Null => "None".into(),
        DraftKind::Number(value) => value.to_string(),
        DraftKind::Object(fields) => format!(
            "{{{}}}",
            fields
                .iter()
                .map(|(key, value)| format!("{}: {}", quote(key), display(value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        DraftKind::String(value) => quote(value),
    }
}

fn quote(text: &str) -> String {
    use std::fmt::Write;

    let delimiter = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(delimiter);
    for ch in text.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch == delimiter || ch == '\\' => {
                out.push('\\');
                out.push(ch);
            }
            ch if ch.is_ascii_control() => write!(out, "\\x{:02x}", u32::from(ch)).unwrap(),
            ch => out.push(ch),
        }
    }
    out.push(delimiter);
    out
}
