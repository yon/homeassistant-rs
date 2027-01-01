//! Scalar conversions shared by condition and script draft schemas.

use ha_core::draft_input::{DraftInput, DraftKind};
use ha_core::template_validation::{
    python_json_number_text, python_whitespace, write_python_quoted,
};
use ha_template::{validate_draft, DraftValidationError};

/// The checked alternatives for a draft field that accepts a boolean or template.
#[derive(Debug)]
pub enum BooleanOrTemplate {
    Literal(bool),
    Template(String),
}

/// Coerce a configuration string without trimming literal strings.
pub fn string(input: &DraftInput) -> Result<String, &'static str> {
    match input.kind() {
        DraftKind::Array(_) | DraftKind::Object(_) => Err("value should be a string"),
        DraftKind::Null => Err("string value is None"),
        DraftKind::String(value) => Ok(value.into()),
        _ => Ok(display(input)),
    }
}

/// Check a boolean field without trying the template alternative.
pub fn boolean(input: &DraftInput) -> Result<bool, String> {
    let text = match input.kind() {
        DraftKind::Bool(value) => return Ok(value),
        DraftKind::Number(value) => return Ok(value.as_f64().is_some_and(|value| value != 0.0)),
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
    Err(format!("invalid boolean value {text}"))
}

/// Try a boolean first, then check template syntax without rendering it.
/// A recoverable template rejection leaves the boolean diagnostic in place.
pub fn boolean_or_template(input: &DraftInput) -> Result<BooleanOrTemplate, DraftValidationError> {
    let error = match boolean(input) {
        Ok(value) => return Ok(BooleanOrTemplate::Literal(value)),
        Err(error) => error,
    };
    match template(input) {
        Ok(source) => Ok(BooleanOrTemplate::Template(source)),
        Err(DraftValidationError::Invalid(_)) => Err(DraftValidationError::Invalid(error)),
        Err(error @ (DraftValidationError::Compiler(_) | DraftValidationError::Unsupported(_))) => {
            Err(error)
        }
    }
}

pub(super) fn template(input: &DraftInput) -> Result<String, DraftValidationError> {
    let source = match input.kind() {
        DraftKind::Array(_) | DraftKind::Object(_) => {
            return Err(DraftValidationError::Invalid(
                "template value should be a string".into(),
            ));
        }
        DraftKind::Null => {
            return Err(DraftValidationError::Invalid(
                "template value is None".into(),
            ));
        }
        DraftKind::String(source) => source.trim_matches(python_whitespace).into(),
        _ => display(input),
    };
    validate_draft(&source)?;
    Ok(source)
}

// Diagnostics show Python's container display in original mapping order.
pub(super) fn display(input: &DraftInput) -> String {
    match input.kind() {
        DraftKind::Array(values) => format!(
            "[{}]",
            values.iter().map(display).collect::<Vec<_>>().join(", ")
        ),
        DraftKind::Bool(value) => if value { "True" } else { "False" }.into(),
        DraftKind::Null => "None".into(),
        DraftKind::Number(value) => python_json_number_text(value),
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
    let mut out = String::new();
    write_python_quoted(text, &mut out);
    out
}
