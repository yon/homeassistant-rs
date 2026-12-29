//! Test-only process adapter for the HA State dictionary operation.

use std::collections::HashMap;
use std::error::Error;
use std::io::{self, Read};

use chrono::{DateTime, NaiveDate, Utc};
use ha_core::{Context, EntityId, State};
use serde::Deserialize;
use serde_json::Value;

type Timestamp = (i32, u32, u32, u32, u32, u32, u32);

#[derive(Deserialize)]
struct Input(
    EntityId,
    String,
    HashMap<String, Value>,
    Timestamp,
    Timestamp,
    Timestamp,
    String,
);

fn timestamp<T: From<DateTime<Utc>>>(parts: Timestamp) -> Result<T, &'static str> {
    let (year, month, day, hour, minute, second, micros) = parts;
    // Chrono also accepts extended years and leap seconds, unlike HA's datetime.
    if !(1..=9999).contains(&year) || micros >= 1_000_000 {
        return Err("invalid year or microsecond");
    }
    NaiveDate::from_ymd_opt(year, month, day)
        .and_then(|date| date.and_hms_micro_opt(hour, minute, second, micros))
        .map(|time| T::from(time.and_utc()))
        .ok_or("invalid date or time")
}

fn read_state(input: impl Read) -> Result<State, Box<dyn Error>> {
    let Input(entity_id, state, attributes, changed, updated, reported, context_id) =
        serde_json::from_reader(input)?;
    Ok(State {
        entity_id,
        state,
        attributes,
        last_changed: timestamp(changed)?,
        last_updated: timestamp(updated)?,
        last_reported: timestamp(reported)?,
        context: Context::with_id(context_id),
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let state = read_state(io::stdin().lock())?;
    serde_json::to_writer(io::stdout().lock(), &state.as_naive_dict())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input() -> Value {
        json!([
            "sensor.room", "23", {"values": [23, null]},
            [1984, 12, 8, 12, 0, 0, 0],
            [1984, 12, 8, 12, 0, 1, 120000],
            [1984, 12, 8, 12, 0, 2, 999999],
            "example"
        ])
    }

    #[test]
    fn builds_state_from_clock_fields_and_context_id() {
        let state = read_state(input().to_string().as_bytes()).unwrap();
        let expected = json!({
            "entity_id": "sensor.room", "state": "23", "attributes": {"values": [23, null]},
            "last_changed": "1984-12-08T12:00:00",
            "last_updated": "1984-12-08T12:00:01.120000",
            "last_reported": "1984-12-08T12:00:02.999999",
            "context": {"id": "example", "parent_id": null, "user_id": null},
        });
        assert_eq!(state.as_naive_dict(), expected);
        assert!(read_state(expected.to_string().as_bytes()).is_err());
    }

    #[test]
    fn rejects_invalid_fields_and_extra_input() {
        let input = input();
        assert!(read_state(format!("{input}{input}").as_bytes()).is_err());
        for (index, value) in [
            (0, json!("invalid")),
            (1, json!(23)),
            (2, json!([])),
            (3, json!("1984-12-08T12:00:00")),
            (3, json!([1984, 2, 30, 12, 0, 0, 0])),
            (3, json!([0, 1, 1, 0, 0, 0, 0])),
            (4, json!([1984, 12, 8, 24, 0, 0, 0])),
            (4, json!([1984, 12, 8, 12, 0, 0])),
            (5, json!([1984, 12, 8, 12, 0, 59, 1000000])),
            (5, json!([1984, 12, 8, 12, 0, 0, 1.5])),
            (
                6,
                json!({"id": "example", "parent_id": null, "user_id": null}),
            ),
        ] {
            let mut bad = input.clone();
            bad[index] = value;
            assert!(read_state(bad.to_string().as_bytes()).is_err(), "{bad}");
        }
    }
}
