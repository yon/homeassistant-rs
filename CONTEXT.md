# Home Assistant terms

| Term | Meaning here |
| --- | --- |
| Home | One Home Assistant installation. Rust owns its state, ordering and access decisions. |
| Domain / entry | An integration type / one configured instance. A domain's isolated worker can host several entries with distinct permissions. |
| Entity | An addressable device capability or virtual object. Its current `entity_id` can change. Preserve stable registry identity when renaming. |
| Provider | Native code or a Python integration that talks to a device. A generation identifies one lifetime of a registration. |
| Request / dispatch / observation | What a caller wants / what happened sending it / what the provider saw. Only the last is evidence of observed state. |
| Context | Causality information linking operations, events and actors. It does not grant authority. |
| Reference | An unmodified, pinned Python HA installation used separately to determine expected behavior. |
| Strict | An upstream test exercising a named Rust operation without access to Python Core. See the [evidence rules](docs/compatibility.md). |
| MCP | Model Context Protocol. A client interface that must respect the caller's permissions and HA exposure policy. |
| Recorder | Historical events, states and statistics. Different from current state, configuration stores and opt-in restart snapshots. |
| Profile | A dated list of devices, workflows, releases and workloads tested together. Loading an integration is only one step. |
