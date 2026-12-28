# Watch upstream Home Assistant

Run `make reference-watch` from the repository root with Git, Bun and the
`uv` version in `reference/manifest.json`. Each check runs in a fresh temporary
directory. Manual results and locks stay untouched. The watcher prints the
report path. If an earlier watch report or lock directory exists, the new
report and locks go into a fresh temporary directory.

**Watch upstream Home Assistant** runs nightly at 04:23 UTC on the default
branch. You can also start it from Actions. It has read access and publishes
the `reference-watch` artifact. It never opens a pull request or updates stable.

## Read the proposal

Open `reference-watch.json`. It includes the reviewed manifest and one result
per check. Each successful candidate names its full dependency lock in
`reference-watch-locks/` beside the report. Actions uploads only this run's
files. The watcher checks the result track, test identity and pinned `uv`
version. It reports changes to the test source digest and verifies each lock
against its reported digest.

- **Stable:** The checker runs the reviewed test on the pinned release first.
  A failed baseline stops the comparison.
- **Next:** Each newer beta, release candidate and final release, including
  patches, runs the same test at its exact commit. `changed` lists differences
  from stable. Compare `observation` in both results to see whether the sample
  changed, even when the test passed on both.
- **Dev:** The nightly development commit is an early warning. Its result
  is separate from release candidates and the stable check.

A difference calls for review. A failed check, missing case, unavailable
commit or invalid lock fails the watch job. The watcher records the error and
continues with the other candidates when it has a baseline. The report includes a failure reason and the last 8 KiB of checker output.
Each check has ten minutes. The comparison stops launching checks after
155 minutes to reserve time to upload the report. A green watch covers only the stock sample. It says
nothing about Rust compatibility.

## Review a change

Reproduce a candidate with `bun reference/check.ts --candidate SHA` using
the full commit from the report. Compare the saved lock with
`reference/requirements.lock`. Review the upstream test changes, security,
permissions and migrations. Give each new difference a reproducer and owner.

Only a final release can replace stable. Follow the
[reference tracks](../docs/compatibility.md#reference-tracks) to update the
pins, fixtures and coverage together in a reviewed change. Rerun affected
Rust cases against the new stock evidence before claiming support.
