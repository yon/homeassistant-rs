//! The shared, opaque Rust batch endpoint.

use std::error::Error;
use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[path = "unit_batch/selected.rs"]
mod selected;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCall {
    request_id: String,
    op: String,
    args: Box<RawValue>,
}

#[derive(Serialize)]
struct WireReply<'a, T> {
    // Keep this header before the result so the relay can copy result bytes.
    request_id: &'a str,
    result: T,
}

fn serve(input: impl BufRead, mut output: impl Write) -> Result<(), Box<dyn Error>> {
    for line in input.lines() {
        let call: WireCall = serde_json::from_str(&line?)?;
        let reply = WireReply {
            request_id: &call.request_id,
            result: selected::dispatch(&call.op, call.args.get()),
        };
        writeln!(output, "{}", serde_json::to_string(&reply)?)?;
        output.flush()?;
    }
    Ok(())
}

fn main() -> Result<(), Box<dyn Error>> {
    serve(io::stdin().lock(), io::stdout().lock())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rust_envelope_rejects_a_pytest_identity() {
        let input = concat!(
            r#"{"request_id":"opaque/04","op":"units.catalog","args":{},"node_id":"test_bulk::test_case"}"#,
            "\n",
        );
        let mut output = Vec::new();
        assert!(serve(input.as_bytes(), &mut output).is_err());
        assert!(output.is_empty());
    }
}
