# Watch upstream Home Assistant

Run `make reference-watch` with Git, Bun 1.5.0 and Docker on a disposable
machine. Docker builds the checker from pinned images. Keep the uv image in
[the Dockerfile](watch.Dockerfile) in sync with [the manifest](manifest.json).
A missing container runtime fails the check. There is no host fallback.

Each target runs as an unprivileged user in a fresh container. The root-owned
checker and input files are read-only for that user. The container has network
access to fetch public upstream code and dependencies, but no host mounts,
shared package caches or prior results. The watcher validates the returned
report and lock before saving them outside the container. A report is evidence
for review, not permission to promote a candidate.

Manual results and locks stay untouched. The watcher prints the report path.
If an earlier report or lock directory exists, the new report and locks go
into a fresh temporary directory.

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
After stable, the watcher checks dev and the newest tag first. It rotates the
remaining tags by ten positions each UTC day so a backlog can make progress
without a shared cache. Each check has ten minutes. After 155 minutes the
watcher marks any remaining targets as over budget and fails the run, leaving
time for upload. A green watch covers only the stock sample. It says nothing
about Rust compatibility.

## Review a change

Reproduce a candidate with `bun reference/check.ts --candidate SHA` using
the full commit from the report. Compare the saved lock with
`reference/requirements.lock`. Review the upstream test changes, security,
permissions and migrations. Give each new difference a reproducer and owner.

Only a final release can replace stable. Follow the
[reference tracks](../docs/compatibility.md#reference-tracks) to update the
pins, fixtures and coverage together in a reviewed change. Rerun affected
Rust cases against the new stock evidence before claiming support.
