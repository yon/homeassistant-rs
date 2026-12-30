//! Literal period validation for a state condition. It grants no timing support.

use super::parse::{dynamic, float_text};
use serde_json::Value;

const SECOND: i128 = 1_000_000;
const MINUTE: i128 = 60 * SECOND;
const HOUR: i128 = 60 * MINUTE;
const DAY: i128 = 24 * HOUR;
const MAX: i128 = 1_000_000_000 * DAY - 1;

const INVALID: Error = Error::Invalid("invalid state duration");
const RANGE: Error = Error::Invalid("Time period is out of range");

pub(super) enum Error {
    Invalid(&'static str),
    Templated,
}

#[derive(Default)]
struct Period {
    whole: i128,
    fraction: f64,
}

impl Period {
    fn add_whole(&mut self, value: i128, scale: i128) -> Result<(), Error> {
        self.whole = value
            .checked_mul(scale)
            .and_then(|micros| self.whole.checked_add(micros))
            .ok_or(RANGE)?;
        Ok(())
    }

    fn add(&mut self, value: f64, scale: i128) -> Result<(), Error> {
        if !value.is_finite() || value.abs() >= i128::MAX as f64 {
            return Err(RANGE);
        }
        self.fraction += value.fract() * scale as f64;
        self.add_whole(value.trunc() as i128, scale)
    }

    fn micros(self) -> Result<i128, Error> {
        // Round fractions once, to the nearest microsecond with ties to even.
        let floor = self.fraction.floor();
        let whole = self.whole.checked_add(floor as i128).ok_or(RANGE)?;
        let rest = self.fraction - floor;
        whole
            .checked_add(i128::from(rest > 0.5 || (rest == 0.5 && whole % 2 != 0)))
            .ok_or(RANGE)
    }
}

fn number(value: &Value) -> Result<f64, Error> {
    match value {
        Value::Bool(value) => Ok(f64::from(u8::from(*value))),
        Value::String(text) if dynamic(text) => Err(Error::Templated),
        Value::String(text) => float_text(text).ok_or(INVALID),
        other => other.as_f64().ok_or(INVALID),
    }
}

fn clock(period: &mut Period, text: &str) -> Result<bool, Error> {
    let offset = text.strip_prefix(['-', '+']).unwrap_or(text);
    let mut parts = offset.split(':');
    let mut integer = || parts.next()?.trim().parse::<i128>().ok();
    period.add_whole(integer().ok_or(INVALID)?, HOUR)?;
    period.add_whole(integer().ok_or(INVALID)?, MINUTE)?;
    if let Some(seconds) = parts.next() {
        period.add(float_text(seconds).ok_or(INVALID)?, SECOND)?;
    }
    if parts.next().is_some() {
        return Err(INVALID);
    }
    Ok(text.starts_with('-'))
}

pub(super) fn validate(input: &Value) -> Result<(), Error> {
    let mut period = Period::default();
    let negate = match input {
        Value::String(text) if text.contains(':') && !dynamic(text) => clock(&mut period, text)?,
        Value::Object(parts) if !parts.is_empty() => {
            for (key, value) in parts {
                let unit = match key.as_str() {
                    "days" => DAY,
                    "hours" => HOUR,
                    "minutes" => MINUTE,
                    "seconds" => SECOND,
                    "milliseconds" => 1_000,
                    key if dynamic(key) => return Err(Error::Templated),
                    _ => return Err(INVALID),
                };
                period.add(number(value)?, unit)?;
            }
            false
        }
        _ => {
            period.add(number(input)?, SECOND)?;
            false
        }
    };
    let micros = period.micros()?;
    let micros = if negate {
        micros.checked_neg().ok_or(RANGE)?
    } else {
        micros
    };
    if micros < 0 {
        return Err(Error::Invalid("Time period should be positive"));
    }
    if micros > MAX {
        return Err(RANGE);
    }
    Ok(())
}
