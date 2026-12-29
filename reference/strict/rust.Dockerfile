FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS build
WORKDIR /build
COPY Cargo.toml Cargo.lock ./
COPY crates/ha-core/Cargo.toml crates/ha-core/Cargo.toml
RUN mkdir crates/ha-core/src && touch crates/ha-core/src/lib.rs && cargo fetch --locked
COPY crates/ha-core crates/ha-core
RUN --network=none cargo build --frozen -p ha-core --example state_dict
# Tests execute candidate code. Only the immutable pre-test stage supplies the binary.
FROM build AS tests
ARG MUTANT=0
RUN --network=none if [ "$MUTANT" = 0 ]; then cargo test --frozen -p ha-core --example state_dict; fi
# A test-side replacement must never reach the assertion.
RUN --network=none printf invalid > /build/target/debug/examples/state_dict && touch /adapter-tests-ok
FROM debian:bookworm-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c
COPY --from=tests /adapter-tests-ok /adapter-tests-ok
COPY --from=build /build/target/debug/examples/state_dict /state_dict
USER 65534:65534
ENTRYPOINT ["/state_dict"]
