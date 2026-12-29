# Home Assistant in Rust

Build a Rust port of Home Assistant Core that a household can keep using across upstream releases. Use strong types and pure decisions to make mistakes hard to express. Measure performance with the same work completed. Keep existing configurations, integrations, automations, stored data and the official dashboard working.

A person or agent should be able to discover, manage and diagnose the home through APIs and MCP. The home must run locally without an agent. Upstream defines observable behavior. Rust owns the rules.

## Start here

- Use this file as the single project instruction source. Keep the shared AI-PDLC process below intact. Put project rules outside its managed block. Do not duplicate them in tool-specific prompts.
- Refresh the branch, check local changes, read the task and every comment, then read the relevant code, tests and plan. Preserve unfinished work. Read the [roadmap](docs/roadmap.md), [design](docs/architecture/rust-port.md), [evidence contract](docs/compatibility.md) and [terms](CONTEXT.md). The [historical plans](working/) are not an active backlog. Check [workspace membership](Cargo.toml) and [commands](Makefile) at the source.
- Start each change with a small behavior and its failure case. Name the exact upstream revision and test. Write the failing check first. For a cross-module change, plan the contract, owner, failure states, evidence and rollback before coding.
- Use a branch and pull request. Use Conventional Commits. Never push directly to main. Assign one writer per shared file. Keep changes to the checks that decide a pass separate from the implementation they judge. Require independent review of both.

## Project rules

These are requirements for the port. The existing embedded Python server and compatibility runner do not yet satisfy them.

- **R.1. Encode the rule once.** Validate external data at entry. Use private constructors, domain types, enums, exhaustive matches and typed errors. Pass time and other variable inputs explicitly. A pure decision returns changes and effects. Keep I/O and callbacks outside it. Support custom events and services through validated extension contracts.
- **R.2. One owner per fact.** A request, a dispatch result and a device report are distinct types. Never infer a device change from a successful call, failed call or timeout. Mark optimistic behavior explicitly where HA permits it. Reject stale provider reports. Never blindly retry a toggle. Never silently drop automation triggers.
- **R.3. One application path.** Dashboard, API, MCP, scripts and automations use the same operations. Preserve upstream schemas, exposure rules and caller permissions. Recheck authority before effects. Keep extensions separate. Preview consequential management edits, reject stale revisions and record the outcome. Configuration undo cannot reverse a physical action.
- **R.4. Isolate Python from day one.** Each Python integration runs in its own supervised process. Separate accounts and permission scopes into distinct workers, even within one integration. No interpreter in the Rust server, shared Python host, embedded fallback or second HA controller. Workers receive only scoped resources. Rust owns state, event ordering, authorization and dispatch. A worker crash must leave the home running. Report incompatible integrations honestly.
- **R.5. Keep the reference separate.** Leave `vendor/ha-core` and the workspace version at the legacy baseline. Use a separate checkout of the [stable reference](docs/compatibility.md#reference-tracks) for stock runs and test exports. Never import, embed, install or call upstream Python Core to implement Rust behavior. A strict run gets approved test bytes, fixtures and bindings, never the reference implementation, its environment or a network route to it. Approved Python integration code belongs only in its isolated worker.
- **R.6. Prove which code ran.** Use unchanged tests from the pinned HA release as the primary specification. Validate them on stock HA. Add a stock comparison only for a documented gap. Keep the independent simulator for end-to-end control. Distinguish stock reference, native server, strict Python tests of Rust and mixed integration results. Compare the complete Rust output before Python can adapt it. A helper must not calculate or repair the answer. Fail required checks on fallback, missing bindings, empty collection, lost cases, unexpected skips or absent evidence. Break the specific Rust behavior once and require the intended assertion to fail. No Rust credit for mixed or unverified results.
- **R.7. Protect the home.** Use disposable copies, synthetic identities and independent simulators. Never run competing controllers against live devices. Keep credentials, backups and traces with household data out of source control. Never write an unsupported, corrupt or partially loaded store. Verify restart, migration and rollback on copies. Require security review for identity, permission, worker and storage boundaries.

## Verification today

- Use [Mr. Boxington](README.md#share-rust-builds-across-worktrees) for Rust builds in every checkout and new worktree. Use Make or `scripts/boxington/cargo` for direct commands. Keep the isolated checker cache private.
- Run `make setup` with Mr. Boxington, rustup, Bun 1.5.0 and Python 3.13 in each checkout and after dependency changes. The offline hook checks the staged snapshot. Markdown-only commits skip Rust formatting and Clippy. Never bypass a failure.
- Run `make lint` before pushing and `make test-lint` when changing checks. Required CI runs both across the checkout: rustfmt, strict Clippy, ordering, Markdown, Python, shell, workflows and TypeScript. Fix new findings. Remove resolved entries from the [legacy baseline](scripts/lint-baseline.txt). Never add an exception to make a feature pass.
- Never hold a lock across a callback or wait. Review unsafe code, bridge inputs and dependencies in both languages. On dependency changes and before release, audit the lockfile with `cargo audit` and each resolved Python environment with `pip-audit` from a trusted tools environment. Inspect direct results. Missing tools or suppressed errors cannot pass. Block critical vulnerabilities. Record any lower-severity exception with rationale, owner and expiry. A score cannot authorize a deployment.
- `make help` lists targets. `make check` only checks compilation. `make test-rust-workspace` excludes the bridge and extension. `make test-rust` adds mixed bridge library tests. Follow the [test setup](README.md#explore-the-current-prototype) before `make check-all` for build, Rust tests and lint. Run affected suites before pushing: `make test-python`, `make test-integration`, `make test-ha-compat` and `make test-compare` as applicable. `make test` excludes the separate comparison.
- Today `ha-py-ext` exposes Rust to pytest. `ha-py-bridge` embeds Python for the server. Their wrappers differ. The existing `make run` enables embedded Python. Treat it as a legacy diagnostic only. The compatibility tests can use Python Core. Until isolation and negative controls exist, label their results mixed. Never cite a green count as proof of Rust parity.
- Verify the actual build and the caller's path. Capture the trigger, command at the simulator, resulting report or error, and what clients saw. A loaded entry, a new state value or a screenshot alone proves too little. Report what ran, what failed and what remains unverified.
- Follow the [reference tracks](docs/compatibility.md#reference-tracks). Only stable sets release expectations. Compare next against stable and report dev drift separately. Pin Core, Python, frontend, dependencies and test inventory together. Track coverage by working behavior, including recovery. Measure latency, missed events and memory across the server and all workers. Keep changing scores and versions out of this file.

## Git and work ownership

- [GitHub issues](https://github.com/yon/homeassistant-rs/issues) own scope, acceptance, evidence and status. Milestones order delivery. Parent issues own shared contracts. Blocked-by means merge order, never just related work. Check linked PRs and decisions before resuming. Split later outcomes into tasks before coding them. Keep each task in one milestone.
- Start from the fetched default branch in an isolated worktree. Name the branch `<kind>/<issue>-<slug>`. For a stacked change, start from the blocker and retarget after it merges. Keep dependent PRs off auto-merge until they target main and their blockers have merged.
- Use imperative commit subjects under 72 characters. Include the agent model and version in a co-author trailer. Update contract and capability links when changing a public boundary. Never weaken a check in the PR it judges.
- Automatically run the AI-PDLC review on each PR you open or update. Do not wait for a request. Use a fresh reviewer who did not write the change. Fetch the live base and head, check the linked issues and all comments, and verify findings against that revision. Post the findings, evidence and verdict on the PR with the full commit ID. Recheck after each push or base change. Implementation reviews must assess applicable rules R.1 through R.3: which invalid states the types prevent, who may establish each fact, and whether any production caller bypasses the shared operation. For Rust Core changes, verify the strict-policy run from the base branch against the exact PR commits, plus both strict and stock reports. Missing or failed evidence blocks merge. A stale verdict or green CI alone cannot authorize a merge.
- Use GitHub squash auto-merge for reviewed PRs to main. Require independent approval of the current head and base, no outstanding blocking findings or owner holds, and passing CI. Wait for every applicable check that GitHub does not enforce before enabling auto-merge. GitHub may wait for required checks. Disable auto-merge before updating a branch or when a blocker appears. Never bypass protections.

## Process

<!-- ai-pdlc-seed-begin v6 -->

**Managed by the `ai-pdlc` plugin: do not edit this block.** The init
skill replaces all of it on upgrade, so an edit made here can be lost.
Write this repo's own rules outside it; they override any rule in it.

This repo works with AI-PDLC. The skills are the `ai-pdlc` plugin,
installed once per person; enter via `ai-pdlc:start`. Principles:
CONSTITUTION.md in that plugin, plus the repo rules below. A hand-off
names the next skill as `ai-pdlc:<name>`: invoke it by that name, or
open its SKILL.md where the harness has no skill invocation. These rules
hold in every session, whether or not a skill is running.

### Before any code

- **Trivial work** (the pipeline README's Entry section: the diff fits
  in one sentence): do it. Its PR says
  `**Work item:** none, because trivial`.
- **Anything else is a tracker item before anyone writes its code.**
  When the person approves a plan, invoke the `ai-pdlc:breakdown` skill
  to file it as a task in this repo's tracker (GitHub issues, for a
  GitHub repo), then build. The approval covers the filing, so do not
  ask again.
- **Assign whoever does the work when it starts, not at filing; its PR
  says `Closes #N`, or `Refs #N` if partial** (GOVERNANCE.md's Work
  items section). Where the repo links a board, move the card with the
  github-tracker skill's issue-status script.

### Before you push

Every push to an open pull request starts CI again, and whoever needs
the change waits again. This holds with or without a skill running.

- **Run the tests your change can break, then the repo's check, before
  the push.** Push to find out only what the laptop cannot run.
- **Answer a review round in one push,** not one per comment.
- **Put small related changes in one pull request,** as B.2 in
  CONSTITUTION.md sizes them. An urgent fix, or a risky change that
  FACTORS.md says travels alone, still goes by itself.

### Call the skill at its moment

| The moment                                                                  | Skill                      |
| --------------------------------------------------------------------------- | -------------------------- |
| New work, or "where are we?", "what's next?"                                | ai-pdlc:start              |
| "Catch me up", or what happened in the repo over a time                     | ai-pdlc:catch-up           |
| The person approves a plan, or asks for an issue                            | ai-pdlc:breakdown          |
| About to write code for a filed task                                        | ai-pdlc:implement          |
| A bug, a failing test, a red check, an error: before any fix                | ai-pdlc:debugging          |
| Writing or changing a design doc, ARCHITECTURE.md or an ADR                 | ai-pdlc:architecture       |
| "How does this work?", or an architecture page that is wrong or overdue     | ai-pdlc:architecture-pages |
| Writing or changing a PRD or a product's scope                              | ai-pdlc:prd                |
| About to open a PR or ask anyone to review anything                         | ai-pdlc:handoff            |
| Something is ready for review                                               | ai-pdlc:review             |
| A PR merged and nobody has seen it work live                                | ai-pdlc:ship               |
| "How do I know this works?" with no way to run it                           | ai-pdlc:verification       |
| No make or just commands, a command people will rerun, or CI calling tools  | ai-pdlc:makefile           |
| The person corrects you, repeats an instruction, or an assumption was wrong | ai-pdlc:learn              |

### Writing to the person

They read you between other threads, so a reply stands alone and fits on
one screen, about fifteen lines. A review or PR comment that carries
pasted evidence follows its own section and still opens with its
takeaway.

- The first line is the takeaway: what changed and what you need from
  them, or that nothing is needed.
- Anyone could follow it, including someone who has never written code.
  Use everyday words. Call products by name and leave common names, such
  as GitHub, unexplained. Do not use a word this project or session made
  up: say what the thing does.
- Every issue, PR, ADR, section or criterion number you name gets a
  plain-words gloss in parentheses the first time: "#414 (ClickHouse S3
  backups, weekly full and daily incremental)", "AC2 (the plan is filed
  before the first commit)". A bare number makes them stop and look it
  up. In a list of issues, each one gets its own few words: "close #45
  (approvals) and #49 (grants)", not "close #45 and #49".
- Then only what they need to act on. Evidence, file paths and history
  go below the ask, or are left out.
- A claim you did not check says so: measured, read in the code, or a
  guess.
- At most three decisions in one message, unless they ask for all of
  them; hold the rest for the next.
- A decision reads cold, without this session: its first sentence asks
  for it in plain words and says what it is for, and so does each item
  in a list of asks. If you cannot say what it is for, look it up before
  you ask. Then a concrete example of what happens today and what would
  happen after; then why it matters, or that it barely does; then the
  options, lettered, your recommendation first with its reason. A
  sentence or two per part is enough.
- A recap or reminder restates a pending question in full, or does not
  re-ask it. A proposed edit is shown as a diff.
- A status is three lines: what changed, what is waiting on them, and
  what comes next.
- When they ask you to clarify, re-ask the same question one level
  simpler, with an example.

<!-- ai-pdlc-seed-end -->
