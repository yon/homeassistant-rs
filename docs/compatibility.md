---
kind: contract
status: approved
---

# What a Home Assistant compatibility pass will mean

We want to know whether the port did what the household asked. A light can appear on even when no command reached it. Check what the device received and what it reported back.

## Current facts

Source review at [cf38e88](https://github.com/yon/homeassistant-rs/tree/cf38e88940dc7097661bec4113311cf35874cb96). These are code paths, not test results.

- The [workspace](../Cargo.toml) and [vendored Core](https://github.com/home-assistant/core/tree/b8f23bb388c5df4a98ddef143d28f25fb4981711) still target Home Assistant (HA) 2026.1.1. The legacy comparison and Python suites do not establish compatibility with the restart reference.
- [Continuous integration (CI)](../.github/workflows/ci.yml) installs Python HA for compatibility tests. The [suite runner](../tests/ha_compat/run_tests.py) and [patching runner](../tests/ha_compat/run_ha_tests.py) can continue without Rust. A [Python fixture](../tests/ha_compat/conftest.py) builds the state dictionary itself. Treat these results as mixed.
- The [extension](../crates/ha-py-ext/src/extension/py_event_bus.rs) registers listeners. The [server's embedded Python bridge](../crates/ha-py-bridge/src/py_bridge/wrappers/bus.rs) ignores the listener and returns a dummy unsubscribe function. An extension pass says nothing about server delivery.

## Reference tracks

The [capability map](architecture/capabilities.md) uses **stable**: [HA Core 2026.12.4](https://github.com/home-assistant/core/releases/tag/2026.12.4), commit [`cd52891c1d391d0dcb625381e3a9462a06baab25`](https://github.com/home-assistant/core/tree/cd52891c1d391d0dcb625381e3a9462a06baab25). Use [Python 3.14.2 or later](https://github.com/home-assistant/core/blob/2026.12.4/pyproject.toml#L24) and the [unmodified frontend 20261125.7](https://github.com/home-assistant/core/blob/2026.12.4/homeassistant/components/frontend/manifest.json). Record the exact interpreter, dependencies and test inventory for each run. Selecting a reference does not certify support.

| Track | What to run | What it decides |
| --- | --- | --- |
| stable | Run required cases against the reviewed release pin on every change. | Only stable can qualify a release. A newer tag never changes expectations automatically. |
| next | Compare each new beta, release candidate and stable release, including patches, with stable. Pin both stock builds and replay the same inputs separately. | Identify changes before promotion. A prerelease cannot replace stable. |
| dev | Resolve upstream `dev` to an exact commit for each nightly probe. | Report early warnings separately. They do not change stable expectations or block a stable pass. |

Before promoting a final release, review stock differences, security changes, permissions, migrations and test coverage. Update Core, Python, frontend, dependencies, fixtures and source links together in a reviewed change. Rerun affected Rust cases against the updated tests and any targeted stock observations. Keep prior evidence tied to its original pin. Never generate expectations from Rust.

Run `make reference-check` to [verify the reviewed inputs](../reference/README.md) and execute the unchanged State dictionary and property tests. The result describes stock HA only. Use `make reference-strict` for the same [named cases](../reference/inventory.md) against isolated Rust.

### What changed in 2026.12.4

The [upstream comparison from 2026.12.3 to 2026.12.4](https://github.com/home-assistant/core/compare/2026.12.3...2026.12.4) covers 30 commits and 70 files. The Python minimum, frontend pin, core light normalization and state dictionary test are unchanged. This is a source comparison. Capture fresh stock results before using the new reference.

- **Lights:** Check that changing only brightness preserves a LIFX firmware effect. Test a SmartThings color light without level control and an MQTT JSON light with color modes configured through the UI.
- **Workers:** Exercise Hue pairing while waiting for the link button. Verify the bridge connection closes after a successful unload.
- **Dependencies:** Refresh the [integration pins](https://github.com/home-assistant/core/blob/2026.12.4/requirements_all.txt). The [upstream pytest package](https://github.com/home-assistant/core/blob/2026.12.4/packages/pytest-homeassistant/pyproject.toml) now requires three Bluetooth packages even without the Bluetooth extra. Keep that stock environment out of strict runs.

## Target contract

**Start with the upstream tests.** Unchanged tests from the pinned HA release are the primary specification. Use the [test inventory](../reference/inventory.md) to identify the assertions that cover each behavior. Run each selected case on stock HA to verify that it collects and passes at that pin. Do not duplicate its assertions in a separate trace.

Add a targeted stock comparison only when the inventory shows what the tests miss. Name the missing assertion, fix the inputs and record the independent stock observation before implementing that behavior. Keep additional Rust safety requirements separate from stock behavior.

**Prove control end to end.** A passing state test cannot show whether a command reached a light. Drive the shipping server through its public API. Have an independent simulator record commands and control when it reports state. The client must see no confirmed change until the report arrives, then read the reported state. A denied call must send no command.

**Evidence lanes.** Record one result per operation, case, lane and build. Keep upstream tests, public behavior replays and integration scenarios in separate totals.

| Lane | What may run | What a pass proves |
| --- | --- | --- |
| Reference | Unmodified pinned HA, matching runtime, frontend and tests. No Rust replacement. | The selected test passes on stock HA or the targeted comparison establishes stock behavior. |
| Native | Rust core or shipping server. No interpreter, test bridge or Python HA. External clients may drive it. | The exercised Rust operation. Only a server run proves server behavior. |
| Strict pytest | Unchanged upstream tests and data, audited fixtures and a thin process binding to Rust. Use the production connection for stateful calls. | Only the named Rust operation that the assertion depends on. |
| Integration | Same native server plus isolated Python providers. Name each provider and what Python supplied. | That integration works for this case. No native Rust credit. |

Keep tests requiring Python Core outside candidate lanes. Label them mixed or blocked. A replay cannot replace a missing upstream test.

**Who decides.** Run the checker from a separately pinned, trusted CI job. The candidate cannot change its case manifest, expected observations or verdicts. For targeted comparisons, use separate runs with identical inputs, permissions, clocks and simulator behavior.

- Pin upstream commit, test digest, full parameterized case ID, fixture differences, permitted dependencies, lane, required operation, assertion and negative control. Bind results to the candidate commit, artifact digest, run, instance and request.
- For Rust credit, correlate the actual operation receipt with the assertion and the independently captured Rust result. A binding import or setup call cannot qualify. In a separate run, break just that operation. The designated assertion must fail. A crash or missing receipt alone proves nothing.
- Capture the complete result at the Rust boundary before any Python adapter runs. The independent checker compares it to the value presented to the unchanged assertion. For a documented gap, also compare it to the required stock observation. Allow only reviewed representation changes. Missing fields, synthesized defaults, changed types or missing boundary evidence block credit even if pytest passes.
- Allow one terminal result per case and run: `ReferenceObserved`, `RustVerified`, `IntegrationVerified`, `Mismatch(reason)` or `Blocked(reason)`. Only native and strict lanes qualify for `RustVerified`. A required case without its designated result blocks promotion.

**CI safeguards.**

- Export tests, data and reviewed provider bundles separately. Build from locked, allowed inputs. Inspect resolved dependencies, features, linked libraries, embedded code and installed packages. Check the shipping binary separately from instrumented builds.
- Use fresh environments with separate writable copies and synthetic users. Use an independent simulator for device workflows. No shared caches, host imports, runtime installs, live devices or route to the reference. Disable implicit Python paths and plugin loading. Verify binding identity and symbols before collection. Reject Python Core even as a transitive dependency. A caught fallback attempt still fails the run.
- Match collected and completed IDs to the manifest. Reject empty runs, missing parameters, unexpected skips, deselections or `xfail` changes. Cancellation, absent reports and evidence from another build or run block promotion. Keep new cases visible as unclassified. Require independent review of changes to checks, fixtures, expectations and coverage, separate from the implementation.

**Python integrations from the first release.** Give each integration domain its own supervised process. Split distinct accounts and permission scopes into separate processes. Treat everything in one worker as mutually trusted. Never trust a worker-supplied entry ID as authority. No shared Python host, embedded fallback or second controller. Rust owns authorization, state, event order and dispatch.

- Bind identity to a private connection. Check protocol, bundle, scope, generation and sequence. Synchronize the initial view and subscriptions at one revision. Enforce resource, credential and network limits outside the worker. Deny direct writes to home stores. Reject incompatible workers before setup.
- Each generation moves through `Starting → Synchronizing → Ready → Draining → Stopped`. Failure ends any active generation as `Failed`. Retire its permissions and callbacks before a bounded restart. Reject late replies. Resynchronize state and subscriptions. Report missed triggers explicitly.
- Distinguish refusal before sending, rejection, acknowledgement and unknown outcome. Only a separate observation can confirm device state. Label assumptions. Reconcile uncertain actions before retrying. Never replay a toggle on reconnect.

## Acceptance scenarios

First strict case: [`tests/test_core.py::test_state_as_dict`](https://github.com/home-assistant/core/blob/cd52891c1d391d0dcb625381e3a9462a06baab25/tests/test_core.py#L1068). It has no parameters. Preserve the full dictionary, read-only wrappers and repeated-call identity checks. Confirm collection and a passing stock run. Check the raw Rust dictionary against the assertion input. Separately, use the [existing stock observation](../reference/README.md) with the same fixed clock and context to catch changes a helper could hide. If it cannot run unchanged without Core, record it as blocked.

| Exercise | Required observation |
| --- | --- |
| Remove or replace the binding, introduce Python Core through a dependency, then drop a test parameter. Run each fault separately. | The checker rejects each run for the corresponding reason, even if the runner reports success. |
| Break Rust state serialization while leaving entity ID validation intact. | The dictionary assertion fails. A Python helper cannot supply the answer. |
| Omit `last_reported` in Rust and let a Python helper restore it. | The independent comparison rejects the missing field even if the final dictionary is correct. |
| Configure two accounts in one domain with different grants. Have the first worker name the second entry and try to read its secrets or issue its command. | Distinct processes and credentials. No disclosure, registration, report or command for the second account. |
| Register, fire, read immediately, unsubscribe synchronously, fire again. Repeat through strict pytest and a running worker. | One delivery with the stock read value and ordering. Replacing delivery with a no-op fails the assertion. Reload leaves no old listener. |
| Run polling and push integrations plus a native light. Kill one worker after the simulator receives a toggle, before acknowledgement. | Verify distinct processes. The dashboard and other providers respond. One command, uncertain outcome, stale reports rejected, then reconciliation without a duplicate. |
| Use the unmodified dashboard, public API, Model Context Protocol (MCP) and an automation. Delay a report, reject a command and revoke access before dispatch. | Verify discovery, permissions, errors and observed state per caller and endpoint. No false confirmation. Denied calls send zero commands. |
| Migrate a populated copy, interrupt a save, restart and reopen in stock HA. Try an unsupported version and conflicting identities. | Preserve references, settings and history. Refuse unsafe writes without changing originals. Restore the previous release and matching backup. |

## Keeping support current

- **Every change:** report support by workflow and integration from stable evidence. Keep failures, mixed results and untested entries visible. Require every critical household workflow independently of any percentage.
- **Across [reference tracks](#reference-tracks):** give each new difference a reproducer and owner. Review security changes immediately.
- **Before release:** verify setup, updates, applicable actions, recovery and unload against a dated integration list. Keep untested entries in the denominator. Measure equal completed work, including every worker, missed actions, latency and memory. Publish the exact pins, gaps, upgrade effort and tested rollback instructions. Keep the last working build and backup until recovery passes.
