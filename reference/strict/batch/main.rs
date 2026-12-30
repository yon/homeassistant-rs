//! The shared, opaque Rust batch endpoint.

use std::error::Error;
use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize};
use serde_json::{value::RawValue, Value};

#[path = "unit_batch/scaling.rs"]
mod scaling;
#[path = "unit_batch/template.rs"]
mod template;
#[path = "unit_batch/units.rs"]
mod units;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WireCall {
    request_id: String,
    op: String,
    args: Box<RawValue>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum OperationResult {
    Unit(units::UnitResult),
    Template(template::TemplateResult),
    Scaling(Value),
}

#[derive(Serialize)]
struct WireReply<'a> {
    // Keep this header before the result so the relay can copy result bytes.
    request_id: &'a str,
    result: OperationResult,
}

fn serve(input: impl BufRead, mut output: impl Write) -> Result<(), Box<dyn Error>> {
    for line in input.lines() {
        let call: WireCall = serde_json::from_str(&line?)?;
        let result = match call.op.as_str() {
            "template.validate" => OperationResult::Template(template::dispatch(call.args.get())),
            op if op.starts_with("scaling.") => {
                OperationResult::Scaling(scaling::dispatch(op, call.args.get()))
            }
            op => OperationResult::Unit(units::dispatch(op, call.args.get())),
        };
        let reply = WireReply {
            request_id: &call.request_id,
            result,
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
    use serde_json::json;

    #[test]
    fn one_stream_routes_conversion_and_template_without_narrowing_numbers() {
        let input = concat!(
            r#"{"request_id":"opaque/09","op":"units.convert","args":{"converter":"AreaConverter","from":"m²","to":"m²","value":9007199254740993}}"#,
            "\n",
            r#"{"request_id":"opaque/02","op":"template.validate","args":{"op":"validate","target":{"kind":"preview","name":"Test","attribute":"state"},"validator":{"kind":"number","return_type":"int","bounds":{"kind":"maximum","max":"18446744073709551617"}},"input":{"value":{"kind":"int","value":"18446744073709551617"},"display":"18446744073709551617"}}}"#,
            "\n",
            r#"{"request_id":"opaque/01","op":"units.convert","args":{"converter":"AreaConverter","from":"m²","to":"m²","value":1.0}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let output = String::from_utf8(output).unwrap();
        assert_eq!(
            output.lines().collect::<Vec<_>>(),
            [
                r#"{"request_id":"opaque/09","result":{"ok":9007199254740993}}"#,
                r#"{"request_id":"opaque/02","result":{"ok":{"result":{"kind":"int","value":"18446744073709551617"},"diagnostic":null}}}"#,
                r#"{"request_id":"opaque/01","result":{"ok":1.0}}"#,
            ]
        );
    }

    #[test]
    fn a_duplicate_template_argument_returns_binding_error_without_an_ok() {
        let input = concat!(
            r#"{"request_id":"opaque/03","op":"template.validate","args":{"op":"identifier","op":"identifier","kind":"repair","platform":"sensor","section_unique_id":"floor","config":{"unique_id":"room"}}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let reply: Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["request_id"], json!("opaque/03"));
        assert_eq!(reply["result"]["error"]["code"], "BindingError");
        assert!(reply["result"]["error"]["detail"]
            .as_str()
            .unwrap()
            .contains("duplicate field"));
        assert!(reply["result"].get("ok").is_none());
    }

    #[test]
    fn scaling_preserves_the_opaque_id_and_rejects_ambiguous_or_invalid_ranges() {
        let input = concat!(
            r#"{"request_id":"opaque/05","op":"scaling.states","args":{"source":["1","10"]}}"#,
            "\n",
            r#"{"request_id":"opaque/06","op":"scaling.states","args":{"source":["1","4"],"source":["1","10"]}}"#,
            "\n",
            r#"{"request_id":"opaque/07","op":"scaling.scale","args":{"source":["1","0"],"target":["1","100"],"value":"2"}}"#,
            "\n",
        );
        let mut output = Vec::new();
        serve(input.as_bytes(), &mut output).unwrap();
        let rows: Vec<Value> = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(
            rows[0],
            json!({"request_id":"opaque/05","result":{"ok":{"kind":"int","value":"10"}}})
        );
        for (row, (id, detail)) in rows[1..]
            .iter()
            .zip([("opaque/06", "duplicate field"), ("opaque/07", "zero")])
        {
            assert_eq!(row["request_id"], id);
            assert_eq!(row["result"]["error"]["code"], "BindingError");
            assert!(row["result"]["error"]["detail"]
                .as_str()
                .unwrap()
                .contains(detail));
            assert!(row["result"].get("ok").is_none());
        }
        assert_eq!(rows.len(), 3);
    }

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
