//! The base fields of a Home Assistant script action draft.

use super::{invalid, key};
use ha_automation::condition::config::scalar::{self, BooleanOrTemplate};
use ha_automation::condition::config::{
    ConfigError, IssueCode, PathPart, Projection, TemplateSource,
};
use ha_core::draft_input::DraftInput;
use ha_template::DraftValidationError;

pub(super) use scalar::string;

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
        "continue_on_error" => scalar::boolean(input)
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

fn enabled(
    input: &DraftInput,
    path: impl FnOnce() -> Vec<PathPart>,
) -> Result<CheckedOption, ConfigError> {
    match scalar::boolean_or_template(input) {
        Ok(BooleanOrTemplate::Literal(value)) => Ok(CheckedOption::Enabled(value)),
        Ok(BooleanOrTemplate::Template(source)) => Ok(CheckedOption::EnabledTemplate(source)),
        Err(DraftValidationError::Invalid(message) | DraftValidationError::Compiler(message)) => {
            Err(invalid(path(), &message, None))
        }
        Err(DraftValidationError::Unsupported(feature)) => Err(ConfigError::Unsupported {
            path: path(),
            feature,
        }),
    }
}
