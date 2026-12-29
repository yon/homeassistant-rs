//! Reviewed test transport. The candidate supplies only the core operations.

use std::collections::HashMap;
use std::error::Error;
use std::io;

use ha_core::{Context, EntityId, State};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Property {
    Domain,
    Name,
    ObjectId,
}

#[derive(Deserialize)]
struct Request(Property, EntityId, String, HashMap<String, Value>);

fn main() -> Result<(), Box<dyn Error>> {
    let Request(property, id, value, attributes) = serde_json::from_reader(io::stdin().lock())?;
    let state = State::new(id, value, attributes, Context::new());
    let out = io::stdout().lock();
    match property {
        Property::Domain => serde_json::to_writer(out, state.entity_id.domain())?,
        Property::Name => serde_json::to_writer(out, &state.name())?,
        Property::ObjectId => serde_json::to_writer(out, state.entity_id.object_id())?,
    }
    Ok(())
}
