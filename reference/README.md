# The stock Home Assistant reference

Run `make reference-check` at the repository root with Git, Bun 1.5.0 and the
[reviewed uv version](manifest.json). Allow network access for public GitHub,
Python and PyPI downloads. Run on a disposable machine with no home credentials.

The check fetches the release tag into a temporary directory and requires the
reviewed commit. It uses an independent Python environment with hash-checked
[dependencies](requirements.lock). Core and its pytest plugin come from the same
commit. It installs the matching frontend package but does not open a browser.
The lock covers this test profile, not every optional integration.

A pass requires the unchanged State dictionary test and all four [property cases](inventory.md), each exactly once.
The result in `reference-result.json` includes input hashes, the node IDs and an
additional stock observation with a fixed clock and context. The observation
makes changed fields visible even if the upstream assertion also changed.
A missing result is a failure. This is [stock evidence](../docs/compatibility.md),
never a test of Rust, light control or the legacy Python bridge.

## Reviewing an upgrade

Use `make reference-watch` to [compare releases and development](WATCH.md). The nightly job publishes the same review report.

On a disposable runner, use `bun reference/check.ts --candidate COMMIT` with the
full upstream commit ID. This resolves the candidate's own constraints and
produces `reference-candidate.lock` and `reference-candidate.json`. A candidate
run checks the dictionary only and never replaces `reference-result.json`.

Compare the results, upstream test bytes, changes to dependencies and security
advisories before changing the reviewed pin. For a final release only, update
the [manifest](manifest.json), lock, linked sources and affected cases in one
review. Verify the release tag and replay the stable check. A failing probe,
prerelease or development commit cannot replace the stable contract.

## Run the upstream State tests against Rust

Use `make reference-strict` with Docker running. To check another checkout's
**committed HEAD**, run `make reference-strict CANDIDATE=/path/to/checkout`
from a clean, reviewed checker. An uncommitted Rust edit is not a candidate.
The command first runs the stock check above. It writes `strict-result.json`
for the unchanged assertions and their negative controls. Require a successful exit and both reports.

- Only the [pinned functions](inventory.md) cross into the pytest image. Verify
  the entire source and exported function digests. The rest of the module, HA
  plugin, Python Core and legacy bridge are absent. The binding supplies the
  datetime type, a fixed context ID from the stock probe, a State process client
  and read-only views. Python owns the cached view's identity. Rust owns all
  dictionary fields, nulls and time formatting. This tests naive timestamps, not context generation, the server or device control.
- For properties, each call forwards the field, ID, state and attributes to a
  [reviewed Rust adapter](strict/state_property.rs). The checker verifies the
  exact request and compares the raw reply and the value returned to the
  assertion with its [literal expectation](strict/properties.ts). No extra
  stock probe is needed.
- The checker builds one clean Rust image and five fault images from the same
  committed revision. Each fault image changes exactly one reviewed
  expression: the dictionary's `last_reported` entry, the domain getter, the
  object ID getter, the fallback name branch or the friendly name branch.
  Each property fault returns a different string. The unchanged test must fail
  at its original assertion line and see that exact string. An object ID fault
  can affect the fallback name, but it cannot count as a fault in the name rule.
- Python and Rust run as separate unprivileged containers with no network,
  writable project files or shared mounts. The checker forwards positional
  inputs and records the raw Rust reply before adapting it. It checks collection,
  phases, the value the assertion received and the independent stock observation.
- Missing binding configuration fails before collection. A missing endpoint
  and an unexpected Python distribution must fail. The
  checker rebuilds a disposable Rust copy without `last_reported`. Only a
  failure at the original equality assertion qualifies. A simulated repair
  makes pytest pass and must still fail the raw result check.
- During pytest, the binding records and refuses `homeassistant` imports.
  A control catches the import error and continues with a valid Rust reply.
  The assertion passes, but the recorded attempt disqualifies the run.
  The isolated image keeps Core out even if this diagnostic fails.
- The checker allocates seven dictionary IDs and two more per property before
  the first preflight. It records the image IDs from its builds separately
  from the test receipts. Before upload it rejects shared fault images and
  matches each receipt to the expected run, image, revision, request and
  process. It also checks each import record. If a check
  fails, preserve the failed evidence separately and rerun the full command.
  Do not fill gaps from an earlier run.
- CI uses the base checkout's checker for Rust changes. A checker change runs
  against unchanged Core sources and manifests. Keep these in separate PRs.
  The trusted checkout supplies the Rust adapter. Changing its bytes blocks
  verification. A separate policy on the base branch compares Git objects
  without running proposed code. Require that policy and both reports before
  crediting an implementation. When PR CI is requested, GitHub runs the
  [independent policy](https://github.com/yon/homeassistant-rs/actions/workflows/strict-policy.yml)
  on the default branch. It is separate from the checks listed on the PR.
  Verify a successful, non-skipped job with the exact PR head and current
  main commit in its run title. No matching job means no credit. A change to
  this workflow itself takes effect only after independent review and merge.

When changing the pin, review the test export, fixtures, assertion lines and
fault replacements together. `strict/core.lock` covers only `crates/ha-core` in a copy
of the root workspace with membership narrowed to that crate. Regenerate it
with `cargo generate-lockfile` in that copy when dependencies change. Check
both image pins against the project runtimes and review the Python allowlist.
