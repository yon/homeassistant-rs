# Upstream Python tests

The current suite can run Python Home Assistant code. Treat these results as **mixed**. Installing the Rust extension does not prove a particular assertion used it. See the [evidence contract](../../docs/compatibility.md) before reporting coverage.

Use a disposable recursive checkout. Follow the Python 3.13 `test-ha-compat` job in [CI](../../.github/workflows/ci.yml): `make setup-venv`, the pinned test dependencies in “Install HA core dependencies”, then `.venv/bin/pip install -e vendor/ha-core` and `make test-ha-compat`. This installs the legacy Core checkout. Use a separate [stable reference](../../docs/compatibility.md#reference-tracks) for the restart. Never reuse either environment for strict checks.

The [setup script](setup.sh) and [runner](run_tests.py) can install Python dependencies. Check the [fixtures](conftest.py), selected cases, skip reasons and import paths. Keep this environment separate from any strict run. For native examples, see the [automation](../../crates/ha-automation/tests/compat_test.rs) and [script](../../crates/ha-script/tests/compat_test.rs) tests run by `make test-rust`.

Use [unchanged tests from the pinned release](../../reference/inventory.md) as the primary specification. Record the revision, full test ID, required Rust operation and assertion. Validate the test on stock HA. Add a separate stock comparison only for a documented gap. A strict candidate must fail the designated assertion when the operation is deliberately broken. Missing bindings, skipped cases and empty runs cannot qualify.
