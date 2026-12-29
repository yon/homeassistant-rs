# Home Assistant capabilities: Python today and the Rust plan

Home Assistant (HA) implements its own event bus and script interpreter. It delegates
template evaluation to Jinja2 and database access to SQLAlchemy. The Rust port should
make the same decision for each capability: what can a library do, and which rules
must the port enforce to keep an existing home working?

**Scope.** The Python column describes [Home Assistant Core 2026.12.4](https://github.com/home-assistant/core/releases/tag/2026.12.4).
Each capability links to the relevant upstream source. The [current workspace](../../Cargo.toml)
targets 2026.1.1. The Rust column is a proposal, not a completion report.
“Evaluate” marks an open library choice. The 36 capabilities are grouped by what
they do, not by which integrations load at startup. Some require configuration.

1. [Core runtime](#1-core-runtime)
2. [Integrations and configuration](#2-integrations-and-configuration)
3. [Automation and execution](#3-automation-and-execution)
4. [Storage and persistence](#4-storage-and-persistence)
5. [Interfaces and management](#5-interfaces-and-management)

The same operation should work from a dashboard, an automation or an agent.
For example, requesting a light change, accepting the command and reporting
the light's state are three different facts. Give each a distinct Rust type.
Keep decisions pure and perform device calls, timers and writes outside them.

```mermaid
flowchart LR
    UI[Official dashboard] --> API[HTTP and WebSocket]
    Agent[Agent] --> API
    Agent --> MCP[MCP tools]
    API --> App[Authorize and resolve targets]
    MCP --> App
    Rules[Automations and scripts] --> App
    App -->|Checked request| Core[Rust state and event ordering]
    Core -->|Command| Device[Native provider or isolated Python worker]
    Device -->|Report| Core
    Core -->|Trigger| Rules
    Core -->|Changes| Store[Persistence and history]
    Core -->|Permitted updates| API
```

## 1. Core runtime

| Capability | How Python HA implements it | Plan for homeassistant-rs |
| --- | --- | --- |
| [Lifecycle](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/bootstrap.py#L324) | HA coordinates staged startup, recovery and shutdown. `asyncio` runs concurrent setup jobs. HA controls dependency order, timeouts and final writes. | Let [ha-server](../../crates/ha-server/src/main.rs) own explicit lifecycle states. Use [Tokio](https://tokio.rs/tokio/topics/shutdown) for tasks, cancellation and shutdown. Keep diagnostics available during migrations and recovery. |
| [Scheduler](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/event.py#L1308) | HA schedules callbacks on the `asyncio` loop. Its [time helpers](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/util/dt.py) use `zoneinfo` and `aiozoneinfo`. [Astral](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/sun.py) supplies solar events. | Use Tokio's monotonic clock for durations. Evaluate [Jiff](https://docs.rs/jiff/) for local calendar time against the existing Chrono implementation. Test daylight saving changes, solar offsets and cancellation with an injected clock. |
| [State machine](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/core.py#L2228) | HA's `StateMachine` is an in-memory entity store. `States` indexes Python dictionaries by entity ID and domain. HA decides when values, attributes and timestamps changed. | Give [ha-state-store](../../crates/ha-state-store/src/lib.rs) one ordered writer for state and indexes. Share immutable values. Preserve repeat reports, forced updates, removals, unknown and unavailable states. |
| [Event bus](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/core.py#L1573) | HA wrote the dispatcher. It uses listener lists, filters, a `deque` for nested events and HA jobs on `asyncio`. Named listeners precede wildcard listeners. | Keep [ha-event-bus](../../crates/ha-event-bus/src/lib.rs). Snapshot ordered listeners before callbacks. Queue nested events in order. Use bounded Tokio channels for work and [broadcast](https://docs.rs/tokio/latest/tokio/sync/broadcast/) only where consumers can recover missed updates. |
| [Service registry](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/core.py#L2693) | HA maps domain and service names to handlers in dictionaries. Registered schemas, including `probatio` schemas, coerce and validate inputs. HA enforces response policies. | Extend [ha-service-registry](../../crates/ha-service-registry/src/lib.rs) with typed commands and explicit results. Register validators for custom services. Use JSON Schema only where it expresses the actual validation rules. |
| [Identity and targeting](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/target.py) | HA maintains separate device, entity, area, floor and label registries. [Service helpers](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/service.py) expand targets into entities. | Extend [ha-registries](../../crates/ha-registries/src/lib.rs). Distinguish stable registry IDs from editable entity names. Resolve overlapping targets once and recheck authority before dispatch. |
| [Context](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/core.py#L1349) | HA passes a `Context` with an ID, optional parent and user through events, states and calls. Its [ULID helper](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/util/ulid.py) uses `ulid_transform`. | Preserve [HA context](../../crates/ha-core/src/context.rs) across tasks and worker messages. Use distinct ID types. Link diagnostic spans to those IDs without treating a nearby device report as proof of causation. |

**Why keep the dispatcher?** If the first listener for A fires B, HA finishes
dispatching A before starting B. That orders listener invocation, not completion
of every async task. A channel can preserve each reader's message order without
enforcing this rule across listeners. A snapshot also cannot recover a missed
motion pulse. Test both cases against [upstream event tests](https://github.com/home-assistant/core/blob/2026.12.4/tests/test_core.py#L1338).

## 2. Integrations and configuration

| Capability | How Python HA implements it | Plan for homeassistant-rs |
| --- | --- | --- |
| [Configuration](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/config.py#L667) | HA uses [annotatedyaml and PyYAML](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/util/yaml/loader.py) to read configuration. HA merges packages and validates configuration with `probatio` and integration schemas. | Evaluate [Saphyr](https://docs.rs/saphyr-parser/) in [ha-config](../../crates/ha-config) for parsing with source locations. Preserve HA scalar rules, includes and secret references. Reparse proposed edits before replacing a file. |
| [Discovery](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/loader.py#L594) | HA matches discoveries to manifests and starts setup flows. Protocol libraries include `zeroconf`, `async-upnp-client` for SSDP, `aiodhcpwatcher`, `aiousbwatcher` and `habluetooth`. | Share HA matching, deduplication and ignore rules. Evaluate [mdns-sd](https://docs.rs/mdns-sd/) for Zeroconf, [BlueR](https://docs.rs/bluer/) on Linux and [rumqttc](https://docs.rs/rumqttc/) for MQTT. Keep other protocol providers isolated until ported. |
| [Configuration flows](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/data_entry_flow.py#L219) | HA's `FlowManager` drives forms, menus, progress and external authorization. Integrations define steps. HA validates responses and manages duplicate entries, options and reauthentication. | Represent each step and outcome as a Rust enum. Let providers supply step data. Expose the same flow ID, validation errors, progress and cancellation to the dashboard and authorized clients. |
| [Integration lifecycle](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/config_entries.py#L739) | HA owns dependency ordering, migration, setup, retry, unload and reload. Its [requirements manager](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/requirements.py) uses `packaging` to parse requirements and `uv` to install packages. | Keep [ha-config-entries](../../crates/ha-config-entries/src/state_machine.rs) for entry transitions. Prepare pinned dependencies before launch. Evaluate [Statig](https://docs.rs/statig/) for each worker's startup, cancellation and recovery states. Reject late replies after reload. |
| [Entity platforms](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/entity_platform.py#L451) | HA's `EntityComponent` and `EntityPlatform` add entities, connect them to registries, schedule polling and remove them. The [platform catalog](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/generated/entity_platforms.py) defines domain vocabularies such as lights and locks. | Model supported features, units and commands in Rust. Keep custom attributes extensible. Normalize zero brightness to off so a typed light command cannot request on at zero. |
| [Data acquisition](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/update_coordinator.py#L101) | HA's `DataUpdateCoordinator` and [Debouncer](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/debounce.py) share refreshes, schedule listeners, accept push updates and track availability. Providers supply the actual device client. | Run one refresh per shared data source. Use Tokio tasks, pooled [reqwest](https://docs.rs/reqwest/) clients for HTTP and immutable results for subscribers. Reconcile state after reconnect. |
| [Extension system](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/integration_platform.py#L172) | HA discovers modules through manifests and Python imports. Integrations register callbacks, services, event types, conditions and triggers with HA itself. | Give native and Python providers the same versioned registration contract. Validate names, schemas and permissions in Rust. Evaluate [Tonic](https://docs.rs/tonic/) with generated Python clients against a framed local socket for worker calls. |

**Process boundary:** the [current bridge](../../crates/ha-py-bridge) embeds Python.
The first release must run each Python integration in its own supervised process.
Separate accounts and permission scopes need distinct workers. No embedded fallback.
Rust owns state, authorization and event order.
Test immediate reads, synchronous unsubscribe and callbacks across the boundary.
Kill a worker after a device receives a toggle but before it replies. Other
integrations must stay responsive. Reconcile the device without sending a second toggle.

## 3. Automation and execution

An automation is an event, a set of conditions and a program of actions.
A finite state machine (FSM) fits a wait or an integration lifecycle, where
the transitions are known in advance. A household's script can define new
branches, loops, variables and parallel work at runtime. HA interprets that
program without recompiling the server.

| Capability | How Python HA implements it | Plan for homeassistant-rs |
| --- | --- | --- |
| [Definition management](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/automation/config.py) | HA expands [blueprints](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/blueprint/models.py), validates definitions with `probatio` and platform validators, then creates automation entities. Invalid definitions can appear as unavailable. | Load both UI and YAML definitions into typed, validated plans. Keep source locations for errors. Replace subscriptions on reload without firing a trigger twice. |
| [Trigger engine](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/trigger/__init__.py#L682) | HA attaches provider callbacks. For example, the [state trigger](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/homeassistant/triggers/state.py) tracks changes and cancels a duration check if the value changes too soon. | Extend [ha-automation](../../crates/ha-automation/src/trigger_eval.rs) with indexed subscriptions and cancellable deadlines. Admit matching triggers in event order. Let integrations register additional trigger types. |
| [Condition engine](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/condition/__init__.py#L346) | HA builds callable checks from config, combines them with `and`, `or` and `not`, and loads integration-specific checks. Templates use the HA template environment. | Keep [typed condition evaluation](../../crates/ha-automation/src/eval.rs) over a read view, trigger data and explicit time. Distinguish false from an evaluation error and preserve short-circuit behavior. |
| [Template engine](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/template/__init__.py#L931) | Jinja2 provides the sandbox and evaluation. HA adds functions, filters, result conversions and [tracking of which entities a render reads](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/template/render_info.py). | Keep [MiniJinja](https://docs.rs/minijinja/) in [ha-template](../../crates/ha-template/src/engine.rs). Track dependencies on each render. Compare undefined values, types and reactivity with HA. Never fall back to Python to hide a missing filter. |
| [Run controller](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/script.py#L2146) | HA's `Script` tracks active runs, uses an `asyncio.Lock` for queued execution and stops existing runs on restart. HA defines the four [run modes](https://www.home-assistant.io/docs/automation/modes/). | Give each automation a controller for single, restart, queued and parallel runs. Track waiting and active work, enforce limits and cancel explicitly. A failed condition must not cancel an existing run. |
| [Script execution](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/script.py#L786) | HA's interpreter executes sequences, branches, repeats, nested scripts, scenes and service calls. Parallel branches use `asyncio.gather` with `return_exceptions=True`. | Compare [Jackdaw](https://docs.rs/crate/jackdaw-wf/0.4.0/source/src/guide/yaml.rs) with repairing [ha-script](../../crates/ha-script/src/executor.rs), which currently runs parallel branches sequentially. Require HA scopes, trace paths, errors and no automatic replay of physical actions. |
| [Wait management](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/script.py#L1516) | HA combines `asyncio` futures and timers with trigger or template subscriptions. It records completion, remaining time and trigger data, then removes listeners. | Race completion, cancellation and timeout with Tokio. A typed terminal result ends the wait once and releases all subscriptions. Replace timeout-only trigger waits and template polling. |
| [Scenes and helpers](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/bootstrap.py#L245) | HA ships separate integrations for scenes, counters, inputs, schedules, timers, people, tags and zones. Each implements its own domain behavior using shared entity and storage helpers. | Extend [ha-components](../../crates/ha-components/src/input_helpers.rs) with typed domain rules. Apply scenes through the same device actions. Keep timer restoration separate from script delays. |
| [Execution traces](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/trace.py) | HA uses Python `contextvars` to track execution paths and changed variables. The [trace integration](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/trace/__init__.py) exposes traces and saves them on shutdown. | Record structured decisions, variables, branch paths and stop reasons for the dashboard and agents. Use [tracing](https://docs.rs/tracing/) for runtime diagnostics. Keep sensitive values out of both. |

**How to choose the script engine:** make one parallel branch fail while another
waits, then let the second finish. [HA waits for every branch](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/script.py#L949)
before raising the first error in definition order. Reject an engine that
cancels siblings on the first error or needs a second interpreter to match HA.

## 4. Storage and persistence

The live state store answers “what is the light doing now?” Restore state answers
“what did this helper remember before shutdown?” Recorder answers “what happened
last Tuesday?” A helper must be able to restore its value even with Recorder disabled.

| Capability | How Python HA implements it | Plan for homeassistant-rs |
| --- | --- | --- |
| [Application storage](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/storage.py#L292) | HA's `Store` manages versioned JSON files in `.storage`, migrations, write locks and delayed saves. [Atomic writes](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/util/file.py) use `atomicwrites-homeassistant`. This [release](https://github.com/home-assistant/core/blob/2026.12.4/pyproject.toml) redirects `orjson` imports to `meteorjson`. | Extend [registry storage](../../crates/ha-registries/src/storage.rs) with Serde and [atomic-write-file](https://docs.rs/atomic-write-file/). Preserve unknown fields, nulls and deleted records. Only a validated load or migration can grant write access. |
| [State restoration](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/restore_state.py) | HA's `RestoreEntity` opts into `core.restore_state`. HA snapshots participating entities and extra data every 15 minutes and at shutdown. Missing entries have a seven-day expiry. | Build a separate snapshot service on versioned storage. Prefer stable registry identity. Test rename, name reuse and restart without history. Do not restore a value as a fresh device observation. |
| [Recorder](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/recorder/core.py) | HA runs a dedicated recording thread. SQLAlchemy provides database access. SQLite is the default. HA owns filtering, batching, retention, [schema](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/recorder/db_schema.py) and migrations. | Implement the [Recorder placeholder](../../crates/ha-recorder/src/lib.rs) with SQLite first. Start with [rusqlite](https://docs.rs/rusqlite/), one bounded writer queue and separate readers. Track accepted and committed writes separately. |
| [History and activity](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/recorder/history/__init__.py) | HA builds SQLAlchemy queries over Recorder data. [Logbook](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/logbook/processor.py) selects meaningful changes and links related events through context. | Query the last value before a time window and the changes inside it. Compare [SQLx checked queries](https://docs.rs/sqlx/latest/sqlx/macro.query_as.html) with rusqlite on populated HA databases. Pick one database layer for both reading and recording. |
| [Statistics and Energy](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/recorder/statistics.py) | HA computes five-minute and hourly summaries. [Sensor logic](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/sensor/recorder.py) handles means, cumulative totals, units and meter resets. SQLAlchemy stores the results. [Energy](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/energy/sensor.py) adds cost calculations. | Use pure Rust functions over committed samples. Preserve HA units and reset rules. Recompute corrected intervals and keep long-term totals when raw events expire. |
| [Backup and migration](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/backup/manager.py) | HA coordinates backup destinations and uses `securetar` for archives. Individual stores migrate their records. [Recorder](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/recorder/migration.py) tracks schema and data migrations separately. | Preserve HA's archive format and migration history. Use SQLite's backup API for consistent database copies. Evaluate [OpenDAL](https://docs.rs/opendal/) for remote destinations. Require restore tests in both directions before claiming compatibility. |

**First migration test:** the [current Rust device registry](../../crates/ha-registries/src/device_registry.rs)
uses format 1.12. [Upstream uses 3.4](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/helpers/device_registry.py#L83).
On a disposable copy, verify that a device split preserves entity references.
Reopen the result in stock HA. If the version is unsupported, startup must
preserve the original files and offer recovery instead of saving an empty registry.

## 5. Interfaces and management

| Capability | How Python HA implements it | Plan for homeassistant-rs |
| --- | --- | --- |
| [Authentication and authorization](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/auth/__init__.py#L559) | HA manages users, providers, sessions and policies. It uses `bcrypt` for local passwords, PyJWT for tokens and `pyotp` for [time-based codes](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/auth/mfa_modules/totp.py). | Replace development credential checks with verified identities and revocable sessions. Evaluate `bcrypt`, `jsonwebtoken` and `totp-rs` against HA credentials and flows. Enforce permissions on every operation and close revoked subscriptions. |
| [APIs](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/websocket_api/commands.py#L540) | `aiohttp` provides HTTP and WebSocket transport. HA implements REST routes, command validation, entity snapshots, deltas and [webhook policies](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/webhook/__init__.py#L247). | Keep [Axum](https://docs.rs/axum/) and [Tower](https://docs.rs/tower/) in [ha-api](../../crates/ha-api). Register the subscription and capture its initial view at the same state revision. Resynchronize slow clients without losing automation events. |
| [Frontend](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/frontend/__init__.py#L341) | HA serves the separately built [home-assistant-frontend](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/frontend/manifest.json) package. Jinja2 renders the entry page. [Lovelace](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/lovelace/__init__.py) manages dashboards and resources. | Serve the matching unmodified frontend. Implement its configuration, resource, translation and subscription contracts. Test login, a live tile, settings, history and reload in a browser. |
| [Capability discovery](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/websocket_api/commands.py#L981) | HA resolves and explains targets and lists applicable actions, triggers and conditions. Its [search tools](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/search/llm.py) query HA data. | Use one permission-filtered catalog for the dashboard, APIs and tools. Generate new typed schemas with [Schemars](https://docs.rs/schemars/). Preserve upstream names, selectors and custom service definitions. |
| [Agent interfaces](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/mcp_server/http.py#L373) | HA uses the Python `mcp` SDK for [server](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/mcp_server/manifest.json) and [client](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/mcp/manifest.json). HA selects tool sets and checks access. [Conversation](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/conversation/manifest.json) uses Hassil and `home-assistant-intents`. | Use [rmcp](https://github.com/modelcontextprotocol/rust-sdk) for the Model Context Protocol (MCP). Match HA's discovery, endpoint policies, tool schemas and results. Route tools through the shared application API. Keep local intent handling usable without a language model. |
| [Administration](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/llm/__init__.py#L171) | HA integrations provide system health, logs, diagnostics, persistent notifications and [repairs](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/repairs/llm.py). Management tools invoke HA operations under administrator permissions. | Combine typed health and repair records with `tracing` and [metrics](https://docs.rs/metrics/). Let authorized clients distinguish a failed device request, a stopped worker and stale history. Redact credentials at collection. |
| [Specialized services](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/assist_pipeline/manifest.json) | HA coordinates installed providers for voice, mobile, media and cloud features. Assist uses `pymicro-vad` and `pyspeex-noise`. [Streaming](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/stream/manifest.json) uses PyAV, NumPy and PyTurboJPEG. | Keep existing protocol and media implementations behind isolated providers where compatible. Give high-volume media separate buffers and limits. Port individual providers when measurements show a benefit. |

**Agent management:** the main MCP endpoint has a read-only option. Individual
tool-set endpoints ignore that option and require an administrator except for
Assist device control. Test discovery and invocation separately with each identity.
As a Rust extension, preview dependent edits before renaming an entity and reject
a stale plan if someone changed a rule in the dashboard. Keep this extension
distinct from upstream tool behavior.

## Where to follow delivery

These issues own the first demonstrations. A successful example does not certify the rest of its category.

| Capability group | Work in GitHub |
| --- | --- |
| Core runtime | [Lifecycle and event order](https://github.com/yon/homeassistant-rs/issues/59), [services and context](https://github.com/yon/homeassistant-rs/issues/57), [targeting](https://github.com/yon/homeassistant-rs/issues/62), [scheduling](https://github.com/yon/homeassistant-rs/issues/64) |
| Integrations and configuration | [Worker isolation](https://github.com/yon/homeassistant-rs/issues/60), [setup, flows and updates](https://github.com/yon/homeassistant-rs/issues/61), [discovery and extensions](https://github.com/yon/homeassistant-rs/issues/69) |
| Automation and execution | [Local rules, scripts, helpers and traces](https://github.com/yon/homeassistant-rs/issues/64), [definition changes](https://github.com/yon/homeassistant-rs/issues/65) |
| Storage and persistence | [Stores and restoration](https://github.com/yon/homeassistant-rs/issues/66), [Recorder, history and statistics](https://github.com/yon/homeassistant-rs/issues/67), [backup and migration](https://github.com/yon/homeassistant-rs/issues/68) |
| Interfaces and management | [Identity and policy](https://github.com/yon/homeassistant-rs/issues/62), [API, dashboard and MCP](https://github.com/yon/homeassistant-rs/issues/63), [administration and specialized services](https://github.com/yon/homeassistant-rs/issues/71) |

## Keeping the map current

When [promoting a new stable reference](../compatibility.md#reference-tracks), update the Python source links and check the
implementation behind each changed contract. Start with unchanged upstream tests.
For gaps in the [inventory](../../reference/inventory.md), compare stock HA and Rust
using the same inputs, permissions, device simulator and populated stores. Check actual
commands, observations and recovery. Record separately what ran in Rust, what an
isolated integration supplied and what remains unverified. A Python test only
counts as evidence for a Rust operation if disabling that operation breaks the
intended assertion and the test cannot call Python Core instead.
