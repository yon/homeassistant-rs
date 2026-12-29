use std::fmt;

use ha_core::{MAX_STATE_LENGTH, STATE_UNKNOWN};

/// A public state write exceeded the character limit.
#[derive(Debug)]
pub struct StateLengthError {
    length: usize,
}

impl StateLengthError {
    pub(super) fn length(&self) -> usize {
        self.length
    }
}

impl fmt::Display for StateLengthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Invalid state with length {}. State max length is {} characters.",
            self.length, MAX_STATE_LENGTH
        )
    }
}

impl std::error::Error for StateLengthError {}

pub(super) struct LiveStateValue {
    text: String,
    fell_back: bool,
}

impl LiveStateValue {
    pub(super) fn validate(text: String) -> Result<Self, StateLengthError> {
        let length = text.chars().count();
        if length > MAX_STATE_LENGTH {
            return Err(StateLengthError { length });
        }
        Ok(Self {
            text,
            fell_back: false,
        })
    }

    pub(super) fn unknown_fallback() -> Self {
        Self {
            text: STATE_UNKNOWN.into(),
            fell_back: true,
        }
    }

    pub(super) fn into_parts(self) -> (String, bool) {
        (self.text, self.fell_back)
    }
}
