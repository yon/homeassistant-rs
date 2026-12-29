---
kind: prd
status: approved
upstream: docs/brainstorm/20261228-rust-port.md
---

# A Rust home that survives device failures and upstream upgrades

A household can control its existing home locally. An authorized person or agent can explain a change, correct a rule and recover after a failed upgrade. The official dashboard shows the same home throughout.

## Problem

A reported success can hide a failed command or a test that ran a different implementation. The [intent](../intents/20261228-rust-port.md) and [baseline](../architecture/rust-port.md#context) identify both failure paths. The [design comparison](../brainstorm/20261228-rust-port.md) explains what we will test before expanding the port.

## Users and outcomes

| User | Observable result | Release evidence for the declared profile |
| --- | --- | --- |
| Resident | Control the same device locally with the agent offline. | Unmodified dashboard, API and automation agree on observed state. No invented confirmations or duplicate actions in the required scenarios. |
| Administrator | Add, diagnose, repair, upgrade and restore the home. | Preserve identities, permissions, automations, dashboards and history on a populated copy. Rehearse a failed upgrade and restoration. |
| Authorized agent | Discover permitted operations, diagnose causes and preview changes through APIs and MCP. | No unauthorized disclosure or dispatch. Stale edits fail. Verify applied changes after restart. |
| Contributor | Prove exactly which work Rust performed. | Unchanged tests from the pinned HA release define expected behavior. Every required case has a verdict for the shipped build. A deliberately broken operation fails the intended assertion. |

## Experience

**Why was the hall light on at 2 a.m.?** Follow the event to a rule revision, decision, command and report. Say which links are missing. Preview a lower brightness after midnight without touching the light. Reject a stale preview if another person changes the rule. After applying a fresh edit, check the official dashboard and restart. Undo restores configuration, never a physical action.

## Scope

The [36 capabilities](../architecture/capabilities.md) describe the port. [Milestones](../roadmap.md) define useful subsets. Each Python integration must run in its own process. One crash must leave unrelated devices responsive. No agent or cloud service is required for local rules. Measure performance with the same authorized workload across stock and Rust, including workers.

## Out of scope

No second controller, dashboard fork, silent Python Core fallback or claim of universal integration coverage. An unsupported setup must identify the gap before it can damage stored data. A passing simulator demonstration does not qualify a household for migration.

## Release criteria

1. Measure stock Home Assistant first. Publish the dated device and workflow list, host, workload, failure cases, soak conditions and variation across repeated runs.
2. Before scoring Rust, record the owner's agreed limits for total memory including workers, time to device observation at the 99th percentile, reliability and integration coverage. Use the same profile and completed work for both systems.
3. Block release if any limit is missing or missed, or if any required household workflow fails. A high overall score cannot offset a failed workflow.

Report the [original targets](https://github.com/yon/homeassistant-rs/blob/cf38e88/docs/architecture.md#success-criteria) alongside the results for comparison: 50% less memory, 90% coverage of popular integrations and seven crash-free days. These figures are not mandatory minimums. The original plan lacked a reproducible baseline and a fixed popularity list.
