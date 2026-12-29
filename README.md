# Home Assistant in Rust

Run an existing home locally, manage it through APIs and MCP, and keep the official Home Assistant dashboard working. Rust lets us encode rules in types, isolate side effects and measure the cost of running the whole home. For example, the receipt for a light command should never be usable as a report that the light turned on.

**Experimental.** This is a port in progress. The [workspace](Cargo.toml) and vendored Core still target 2026.1.1. The [capability map](docs/architecture/capabilities.md) compares 36 capabilities with Home Assistant Core 2026.12.4, the [stable reference for the restart](docs/compatibility.md#reference-tracks). Neither version is certified. Existing Rust crates cover state, events, services, configuration, automations and APIs. The integration path still embeds Python. The release design requires a separate supervised process for every Python integration.

## Where to start

- [What the port must do](docs/prd/rust-port.md) and [how the new design differs](docs/architecture/rust-port.md)
- [Delivery roadmap](docs/roadmap.md) and [GitHub milestones](https://github.com/yon/homeassistant-rs/milestones)
- [What a compatibility result proves](docs/compatibility.md) and [contributor instructions](AGENTS.md)

Use the [unchanged tests from the pinned HA release](reference/inventory.md) as the primary specification. `make reference-strict` runs the State dictionary and property tests on [stock HA and isolated Rust](reference/README.md). The first end-to-end demo still needs an independent simulator to show that the light received the command and reported its state.

## Share Rust builds across worktrees

Install [Mr. Boxington](https://mr-boxington.jdx.dev/) once per machine.
Put `mbx` on PATH or install it with `mise use --global mr-boxington@2.6.1`.
Run `make setup` in each worktree. Make, the commit hook and Python extension
builds use the [Cargo launcher](scripts/boxington/cargo). If it cannot find
`mbx`, install it and retry. No downloads occur in the hook.

For direct commands use `scripts/boxington/cargo check -p ha-core`. For plain
`cargo` in terminals and editors, enable the [mise Rust option](https://mr-boxington.jdx.dev/setup.html)
`mr_boxington = true` and activate mise in that environment. Cargo's
`rustc-wrapper` setting cannot replace this step. Run `mbx doctor` to diagnose
setup. Repeat a check in a fresh worktree and inspect the cache hits or copied
build units. Keep separate target directories. Never share one writable target
across branches. Use `mbx gc --dry-run` to inspect cleanup before pruning.

CI uses the pinned action with GitHub's cache for Rust jobs. The isolated
assertion builds use a checksum-verified copy inside Docker. They never mount
host caches or share writable storage with stock HA or another candidate.

## Explore the current prototype

Use a disposable environment with synthetic users and devices. The prototype has incomplete authentication and may write storage or contact devices. Keep it off public networks and away from a live home.

```sh
git clone --recursive https://github.com/yon/homeassistant-rs.git
cd homeassistant-rs
make help
make setup
make check
make build
```

Install [Mr. Boxington](#share-rust-builds-across-worktrees), rustup, Bun 1.5.0 and Python 3.13 before setup. Run `make setup` once per checkout and again when tool pins or dependencies change. It installs [the workspace Rust toolchain](rust-toolchain.toml) and lint tools, caches Rust dependencies and enables the hook.

Before each commit, Git checks a temporary copy of the staged files offline. An unstaged fix does not count. Markdown-only commits skip Rust formatting and Clippy. Required CI runs the full lint suite and hook tests even if someone skips the hook. Run `make lint test-lint` to reproduce those checks locally.

`make run` starts the legacy server with embedded Python. The [Makefile](Makefile) sets Python and frontend paths. The default port is 8123. The running server reads `HA_CONFIG_DIR` and `HA_PORT`.

For bridge and Python tests, install the development dependencies in the disposable environment with `.venv/bin/pip install -e vendor/ha-core`. The [compatibility job](.github/workflows/ci.yml) also installs the pinned test plugins. Results using those dependencies are mixed.

| Command | What it checks today |
| --- | --- |
| `make lint` | Rust formatting and Clippy, ordering, Markdown, Python, shell, Actions and TypeScript. Requires Bun 1.5.0 and Python 3.13. |
| `make check` | Workspace compilation |
| `make test-rust-workspace` | Workspace tests without the Python bridge or extension. Needs the pinned integration metadata. |
| `make check-all` | Build, workspace and mixed bridge tests, and lint |
| `make test-python` | Python extension and bridge suites |
| `make test-integration` | Server integration tests |
| `make test-ha-compat` | [Upstream tests with a mixed runtime](tests/ha_compat/README.md) |
| `make test-compare` | [Separate API comparison](tests/comparison/README.md) with both servers running |

Use [the workspace manifest](Cargo.toml) to find crates and [the glossary](CONTEXT.md) for project terms. Historical plans and assessments explain previous work. GitHub owns the active backlog.
