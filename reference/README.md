# The stock Home Assistant reference

Run `make reference-check` at the repository root with Git, Bun 1.5.0 and the
[reviewed uv version](manifest.json). Allow network access for public GitHub,
Python and PyPI downloads. Run on a disposable machine with no home credentials.

The check fetches the release tag into a temporary directory and requires the
reviewed commit. It uses an independent Python environment with hash-checked
[dependencies](requirements.lock). Core and its pytest plugin come from the same
commit. It installs the matching frontend package but does not open a browser.
The lock covers this test profile, not every optional integration.

A pass requires one execution of the unchanged upstream state dictionary test.
The result in `reference-result.json` includes input hashes, the node ID and an
additional stock observation with a fixed clock and context. The observation
makes changed fields visible even if the upstream assertion also changed.
A missing result is a failure. This is [stock evidence](../docs/compatibility.md),
never a test of Rust, light control or the legacy Python bridge.

## Reviewing an upgrade

Use `make reference-watch` to [compare releases and development](WATCH.md). The nightly job publishes the same review report.

On a disposable runner, use `bun reference/check.ts --candidate COMMIT` with the
full upstream commit ID. This resolves the candidate's own constraints and
produces `reference-candidate.lock` and `reference-candidate.json`. A candidate
run never replaces `reference-result.json`.

Compare the results, upstream test bytes, changes to dependencies and security
advisories before changing the reviewed pin. For a final release only, update
the [manifest](manifest.json), lock, linked sources and affected cases in one
review. Verify the release tag and replay the stable check. A failing probe,
prerelease or development commit cannot replace the stable contract.
