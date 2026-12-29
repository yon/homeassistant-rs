---
kind: architecture
status: approved
upstream: docs/prd/rust-port.md
---

# How Home Assistant in Rust will run the home

The dashboard will no longer show a light as on just because someone asked to turn it on.
People, automations and agents will use the same rules to control the home and find out what happened.
If one Python integration crashes, the rest of the home will keep running.

## Context

**Baseline, reviewed December 28, 2026.** These are source findings from
[`cf38e88`, February 10, 2026](https://github.com/yon/homeassistant-rs/tree/cf38e88).
The [workspace](https://github.com/yon/homeassistant-rs/blob/cf38e88/Cargo.toml#L23) targets Home Assistant (HA) 2026.1.1.

| What exists | What can go wrong |
| --- | --- |
| Rust already [validates entity IDs](../../crates/ha-core/src/entity_id.rs) and [checks setup transitions](../../crates/ha-config-entries/src/state_machine.rs). The server embeds Python for integrations. | The [service handler](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-server/src/main.rs#L1181) can write the requested state after a missing entity or failed call. |
| Python tests can use a [separate Rust instance](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-py-ext/src/extension/py_home_assistant.rs#L99) or [fall back to Python](https://github.com/yon/homeassistant-rs/blob/cf38e88/tests/ha_compat/run_tests.py#L1074). | The [extension](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-py-ext/src/extension/py_event_bus.rs#L87) registers listeners. The [server bridge](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-py-bridge/src/py_bridge/wrappers/bus.rs#L72) returns a dummy unsubscribe function. |
| [Login](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-api/src/auth.rs#L135) and [WebSocket authentication](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-api/src/websocket/connection.rs#L221) accept unchecked credentials. [Recorder](https://github.com/yon/homeassistant-rs/blob/cf38e88/crates/ha-recorder/src/lib.rs) is empty. | A working screen proves neither access control nor recoverable history. |

**Restart target, December 28, 2026.** Start with [HA 2026.12.4](https://github.com/home-assistant/core/releases/tag/2026.12.4)
and its unmodified frontend. Use the [stable pin](../compatibility.md#reference-tracks) in a separate environment. Preserve existing configurations, integrations, automations and data.
Make APIs and the Model Context Protocol (MCP) primary management interfaces. The home must work locally without an agent.
Encode rules once in Rust types and pure functions. Measure both runtime cost and the work to keep up with HA.

Before running strict tests or building a worker, prove a compatible runtime in a clean environment. [HA 2026.12.4 requires Python 3.14.2 or later](https://github.com/home-assistant/core/blob/2026.12.4/pyproject.toml#L24). The [workspace](../../Cargo.toml) requests PyO3 0.22. The local resolution, [0.22.6, supports through Python 3.13](https://github.com/PyO3/pyo3/blob/v0.22.6/pyo3-ffi/build.rs#L21). Record the actual resolution on each build. Use a thin process binding to call Rust from the pinned Python runtime. A missing endpoint must fail the call. Keep the binding and interpreter out of the shipping server.

The [project rules](../../AGENTS.md) govern changes. The [capability map](capabilities.md)
compares upstream behavior with proposed implementations. The [roadmap](../roadmap.md) sets delivery order.
Everything below describes the target.

**One home, one authority.** Rust orders changes. Each provider, the integration responsible for a device, reports what it observes independently.

```mermaid
flowchart LR
    C[Official dashboard, APIs and MCP] -->|Request and identity| A[Application]
    W[Automations and scripts] -->|Action and context| A
    A -->|Checked intent| H[Rust state and event owner]
    H -->|Authorized work| D[Dispatcher]
    D -->|Command| N[Native provider]
    D -->|Scoped command| P[One worker per Python integration]
    N -->|Receipt| D
    P -->|Receipt| D
    D -->|Dispatch outcome| A
    N -->|Observation| H
    P -->|Observation| H
    H -->|Ordered triggers| W
    H -->|Changes| S[Storage and Recorder]
    H -->|Current view| A
    A -->|Result and permitted updates| C
```

## Contract

**Example: one light.** Resolve profiles and capabilities first. [Zero brightness means off](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/light/services.py#L44).
Match [HA brightness normalization](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/light/const.py#L153): clamp integer brightness to 0 through 255 before constructing the intent. Leave omitted brightness unspecified. The proposed Rust interface keeps commands, receipts and observations distinct.

```rust
enum LightIntent { Off, On { brightness: Option<NonZeroU8> } }
enum Refusal { Invalid, Forbidden, Unsupported, Unavailable, Stale, Busy }
enum Dispatch { Unsent(Refusal), Accepted, Rejected(ProviderError), OutcomeUnknown }
enum Observation { Reported(DeviceReport), Assumed(OptimisticReport) }
enum EditEnd { Applied(Revision), Conflict, Denied, Expired, Failed, RecoveryRequired }

fn decide(view: &View, intent: CheckedIntent, now: Instant) -> Result<Decision, Refusal>;
fn admit(home: &mut Home, decision: Decision) -> Result<PendingEffect, Refusal>;
async fn dispatch(effect: PendingEffect) -> Dispatch;
fn observe(home: &mut Home, scope: &ReportScope, report: Observation) -> Result<Sequence, Refusal>;
```

**Failure and retry.** A refusal sends nothing. Retry busy or unavailable work within a limit only when definitely unsent.
Recheck permissions, target, revision and provider generation before sending. A timeout after sending ends the attempt as `OutcomeUnknown`.
Reconcile before acting again. Never replay a toggle automatically.
An observation can precede the receipt or come from a wall switch. Label optimistic values only where HA permits them.
Explicit state edits and restored values have separate origins.

## Structure

| Owner | Interface and private responsibility |
| --- | --- |
| Application | Adapt HA requests and tool schemas. Resolve overlapping targets once using stable registry identities. Keep access policy and session revocation here. Validate custom actions against registered schemas. |
| Domain and runtime | Pure rules take facts and time and return changes and effects. One Rust writer commits state, indexes and sequence together. Bounded queues move slow work outside that step. |
| Events and programs | Snapshot listeners in order. Dispatch the current event before nested events without waiting for async listeners to finish. Never hold a lock across callbacks. Interpret scripts with branches, waits, parallel runs, cancellation and traces. Reserve state machines for fixed lifecycles. |
| Supervisor and providers | One active provider per entity. Native code and Python workers use one versioned contract. Workers keep device clients, callback handles and a disposable, scoped view. Rust owns registrations and ordering. |
| Persistence | Keep versioned configuration and registries, opt-in restore snapshots and SQLite Recorder history separate. Track queued and committed writes independently. Helpers must restore with Recorder disabled. |

**Worker lifecycle.** From day one, each Python integration domain runs in its own process.
Split different accounts and permission scopes into separate workers, even for the same domain.
Bind each connection to that scope before setup. Deny setup if secrets or permissions cannot be isolated.
Each setup of a configuration entry gets a fresh identity, its generation, and scoped permissions.
Pin dependencies before launch. A worker starts, synchronizes its snapshot and subscriptions at one revision,
becomes ready, drains and ends `Stopped`. Failure at any active step ends that generation `Failed`.
Revoke its registrations, reject late messages, restart with bounded backoff and reconcile. No embedded fallback or second controller.
An integration that requires shared Python objects stays unsupported until an adapter proves equivalent behavior.

## Invariants

| Rule | Enforcement |
| --- | --- |
| Adapters depend on application interfaces, which depend on the domain. The domain cannot import transport, storage, Python or runtime code. | Check resolved Cargo dependencies. Inspect the server binary and package for interpreters and embedded Python. |
| Dispatchers cannot publish observations. Only a validated store can grant write access. | Private constructors and compile-fail tests. Reject expired scopes and corrupt, partial or unsupported stores. Verify original bytes survive restart. |
| Slow clients can resynchronize. An accepted automation trigger cannot disappear silently. | Under overload, compare independent input sequences with admitted runs and explicit failures. A snapshot cannot recover a missed motion pulse. |

## Threat map

| Principal | Allowed | Boundary | Control and owner | Source |
| --- | --- | --- | --- | --- |
| User or agent | Discover and act within scope | Hidden devices and administration | Application checks endpoint policy, exposure and permissions on discovery, execution and updates. Close revoked subscriptions. | [HA interfaces](capabilities.md#5-interfaces-and-management) |
| Worker | Report owned entities and request actions | Other providers, credentials and files | Supervisor binds identity and generation to the connection. Restrict files, network, resources and secrets at the operating system. Process separation alone only contains crashes. | [Integration boundary](capabilities.md#2-integrations-and-configuration) |
| Imported data or device | Supply configuration or reports | Execution and unrelated stores | Parsers constrain paths, sizes, versions and schemas. Reject invalid messages before mutation. | [Storage](capabilities.md#4-storage-and-persistence) |
| Candidate build | Run assigned cases | Reference answers and pass criteria | Independent checker owns fixtures, inventory and observations. Isolate reference and candidate environments. | [Evidence rules](../../AGENTS.md) |

## Interaction contract

**Control and explain.** Send the same hall light request through the dashboard, API, MCP and an automation.
Equivalent authority yields the same decision. Denial sends zero commands. Acceptance preserves HA's reply semantics.
Only the provider's observation updates the device view. Follow context from trigger through rule, dispatch and report.
Show missing evidence rather than inferring cause from timing. Verify keyboard focus, labels and error announcements through reconnect in the official frontend.

**Rename safely.** Preserve upstream tools. In a separately versioned extension, preview an entity ID change and dependent rule edits without device calls.
Stop on unresolved required references. Bind the plan to the caller, targets, revisions and expiry. A concurrent dashboard edit requires a fresh preview.
Deduplicate retries, save through the shared configuration writer and verify both views after reload.
An interrupted edit must recover or block conflicting writes as `RecoveryRequired`. Undo checks the current revision and restores configuration only.

## Operability

**Prove one room.** Start with [native light control](../roadmap.md#first-demonstration) against an independent simulator. Then extend the same demonstration on disposable copies.
Use a native light and two Python domains in distinct processes. Subscribe, fire, unsubscribe synchronously and fire again.
Expect one callback and verify immediate reads. Kill one worker after the simulator receives a toggle but before its reply.
Verify one command, uncertainty, a responsive second provider and dashboard, rejection of the old generation and recovery through a public state read.

**[Count only demonstrated behavior](../compatibility.md).** Report stock reference, native Rust, strict upstream pytest and mixed integration results separately.
Pin Core, frontend, dependencies and exact test cases together. Validate the unchanged tests on stock HA, then export them and their data into a clean environment with the thin process binding.
Add a stock comparison only for a gap in the [test inventory](../../reference/inventory.md).
Exclude Python Core, including transitive installs, cached imports, dynamic payloads and access to the reference.
Import guards alone miss retained functions. Fail on fallback, missing operations, empty collection, lost cases or unexpected skips.
Break the specific Rust operation and require the intended assertion to fail. Python serialization earns no Rust credit for calling Rust ID validation.

**Measure completed work.** Correlate redacted traces with request, context, revision, worker generation and Recorder checkpoint.
Track missed events, duplicate commands, restarts, queue delay, history lag, startup, total memory across processes and 99th percentile time to observation.
Compare stock releases first on upgrades. Review changed expectations before comparing Rust.

**Rollback.** Rehearse on a populated copy. [Rust expects device registry 1.12; HA uses 3.4](capabilities.md#4-storage-and-persistence).
Verify references and unknown fields, interrupt migration and reopen supported output in stock HA.
On failure, stop the candidate and workers, restore the matching pre-upgrade configuration, stores and consistent database backup,
then start only the previous controller. Verify identities, rules, history and fresh device reports. Restoring files cannot reverse physical actions.

## Alternatives considered

- **Repair each existing handler.** Less initial change, but clients could disagree on authorization and failure. Compare `handle_light(request, session, provider)` with `decide → admit → dispatch` on the same native fixture. Keep one provisional path. Revisit it with isolated workers, the official dashboard and an upstream change before claiming lower maintenance cost. See the [comparison protocol](../brainstorm/20261228-rust-port.md).
- **Embed Python or pool integrations.** Saves process overhead but lets one crash interrupt unrelated domains.
- **Give every entity its own queue.** Adds coordination for cross-entity rules and listener order. Partition only if measurements show the ordered writer limits throughput.
