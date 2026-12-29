FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS build
# Reuse the State checker's pinned tools and dependency cache inputs.
ARG TARGETARCH
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) arch=x86_64; sha=312a9c80a47797055e9f6ceea6cc714dc4e649a0ff835ca004abac51fe2fe53b ;; \
      arm64) arch=aarch64; sha=044565c996bbb546239feb792f567256609b9acb26fc2fa5d98a253173eb1cfb ;; \
      *) exit 1 ;; \
    esac; \
    curl -fsSL "https://github.com/jdx/mr-boxington/releases/download/v2.6.1/mbx-$arch-unknown-linux-gnu.tar.gz" -o /tmp/mbx.tar.gz; \
    echo "$sha  /tmp/mbx.tar.gz" | sha256sum -c -; \
    tar -xzf /tmp/mbx.tar.gz -C /usr/local/bin mbx; \
    rm /tmp/mbx.tar.gz
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates/ha-core/Cargo.toml crates/ha-core/Cargo.toml
RUN mkdir crates/ha-core/src && touch crates/ha-core/src/lib.rs && mbx fetch --locked
COPY crates/ha-core crates/ha-core
# Only the process envelope is handled here. The reviewed adapter owns dispatch.
COPY <<'RS' crates/ha-core/examples/unit_batch.rs
#[path = "unit_batch/units.rs"]
mod units;
use serde::Deserialize;
use serde_json::{json, value::RawValue};
use std::io::{self, BufRead, Write};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    v: u8,
    kind: String,
    run_id: String,
    case_id: Option<String>,
    node_id: Option<String>,
    seq: u32,
    phase: String,
    op: String,
    args: Box<RawValue>,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let run_id = std::env::args().nth(1).ok_or("missing run id")?;
    let mut output = io::stdout().lock();
    for line in io::stdin().lock().lines() {
        let call: Call = serde_json::from_str(&line?)?;
        let collection = call.op == "units.catalog";
        if call.v != 1 || call.kind != "call" || call.run_id != run_id
            || if collection {
                call.case_id.is_some() || call.node_id.is_some()
                    || call.seq != 0 || call.phase != "collection"
            } else {
                call.case_id.is_none() || call.node_id.is_none() || call.seq == 0
                    || !matches!(call.phase.as_str(), "setup" | "call" | "teardown")
            }
        {
            return Err("invalid call envelope".into());
        }
        let result = units::dispatch(&call.op, call.args.get());
        writeln!(output, "{}", json!({
            "v": 1, "kind": "reply", "run_id": run_id, "case_id": call.case_id,
            "seq": call.seq, "result": result
        }))?;
        output.flush()?;
    }
    Ok(())
}
RS
RUN --network=none mbx build --frozen -p ha-core --features serde_json/raw_value --example unit_batch
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
COPY --from=build /build/target/debug/examples/unit_batch /unit_batch
USER 65534:65534
ENTRYPOINT ["/unit_batch"]
