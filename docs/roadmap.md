# Delivering the Rust port

Start with a light and an independent simulator. The first proof is small enough to inspect: the simulator sees the command, Rust waits for the report and a client reads the result. Repeat that proof as the home grows.

[GitHub milestones](https://github.com/yon/homeassistant-rs/milestones) own delivery order. Follow a milestone for active issues, native blockers and review history. This page explains why the order matters. The [requirements](prd/rust-port.md), [design](architecture/rust-port.md) and [compatibility contract](compatibility.md) apply throughout.

| Outcome | Demo before advancing | What this settles |
| --- | --- | --- |
| [1. Control a light](https://github.com/yon/homeassistant-rs/milestone/1) | Send an authorized API command to a simulator. Withhold its report, reject a call and break a Rust operation. | A receipt cannot confirm a device change. The checker must detect a wrong implementation. Compare typed decisions with a localized repair. |
| [2. Isolate integrations](https://github.com/yon/homeassistant-rs/milestone/2) | Run two Python domains and a native provider. Crash one mid-command, reload and reconcile. | Verify callback order, fresh polling and no duplicate action. Test the real worker connection. |
| [3. Manage the home](https://github.com/yon/homeassistant-rs/milestone/3) | Discover and control a room from MCP and the stock dashboard. Revoke access during a session. | Shared policy, scoped discovery and consistent updates across clients. |
| [4. Explain and edit a rule](https://github.com/yon/homeassistant-rs/milestone/4) | Trace a night light, preview an edit, conflict with a dashboard change, reapply and undo. | Rule execution stays local. Versions protect edits. |
| [5. Move and recover a home](https://github.com/yon/homeassistant-rs/milestone/5) | Import a populated copy, interrupt a save, restart, inspect history and restore the prior release. | Prove compatibility of each store before trusting an existing home. |
| [6. Run a representative home](https://github.com/yon/homeassistant-rs/milestone/6) | Add integrations from the published profile, operate offline where supported and recover failures under load. | Evaluate usefulness, integration gaps and whole-system performance. |
| [7. Upgrade across releases](https://github.com/yon/homeassistant-rs/milestone/7) | Move the same home to the next supported release, verify the UI and tools, then roll back on copies. | Measure the effort to stay current and publish exactly what works. |

## First demonstration

First [pin and run stock HA](https://github.com/yon/homeassistant-rs/issues/93). Use the [stable reference](compatibility.md#reference-tracks) in a clean environment, separate from the legacy checkout. Before [capturing stock results](https://github.com/yon/homeassistant-rs/issues/74), check that the task, test source and running Core all name the same stable commit. Resolve any mismatch before recording evidence.

Freeze the simulator, inputs, permission cases, expected event order and failure traces independently. Keep observed stock behavior separate from additional Rust guarantees. Never take expected results from either contender.

Then build [native control](https://github.com/yon/homeassistant-rs/issues/73) while a separate change establishes the [independent checker](https://github.com/yon/homeassistant-rs/issues/76). Compare [both designs](https://github.com/yon/homeassistant-rs/issues/84) on the same verified workload. The choice covers native light control only. Recheck it with workers in milestone 2, the dashboard and MCP in 3, and an upstream change in 7.

## How to execute

1. Open a milestone. Read the component parent, task, comments, linked changes and blockers. The parent owns one shared contract. A milestone is a delivery target, not a reason to block unrelated work.
2. Expand later component outcomes into small tasks when their inputs are known. Each task gets a native type, one parent and milestone, a failing example, a demo and a check for each acceptance criterion. Link only real merge prerequisites. Assign at start. Findings need a reproducer before classification as bugs.
3. Before implementation, capture stock outputs and versioned fixtures independently. Separate changes to the judge from the behavior it checks. Use a simulator and fresh home per run. A task closes on merged evidence. A parent closes when the combined demonstration passes.
4. Start [comparing releases](https://github.com/yon/homeassistant-rs/issues/95) with the first fixture. Follow the [stable, next and dev policy](compatibility.md#reference-tracks). Compare stock releases before updating expectations. Open a follow-up issue for each difference and rerun affected cases. Publish gaps and recovery steps with the tested build. The seventh milestone proves one upgrade, then repeat that process for each new target.

## Carry forward behavior, retire obsolete instructions

The [February plans](../working/plans/) and [older implementation plans](plans/) are historical. Keep their regression cases for identifiers, flow cancellation, unload, polling, service errors, registry migration and client replies. Reconsider local component-loading changes against the worker boundary before reusing them. Keep refactors tied to demonstrated behavior. Retire the embedded-host design, simulated success, load-count targets and tool-specific agent workflows. Read [the original architecture](https://github.com/yon/homeassistant-rs/blob/cf38e88/docs/architecture.md) for the previous design.
