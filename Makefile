# Home Assistant Rust - Makefile
#
# Run `make help` to see all available targets.

# Keep Cargo subprocesses (including maturin) on the same path as direct builds.
BOXINGTON := $(CURDIR)/scripts/boxington
export PATH := $(BOXINGTON):$(PATH)

# Python virtual environment
# PYTHON_BIN: System Python used to create the venv
# PYTHON: Python inside the venv (used after venv exists)
PYTHON_BIN := $(shell command -v python3.13 2>/dev/null || command -v python3)
VENV := .venv
VENV_BIN := $(VENV)/bin
PYTHON := $(VENV_BIN)/python
MATURIN := $(VENV_BIN)/maturin
VENV_STAMP := $(VENV)/.stamp

# Ensure PyO3 uses the venv Python (not system Python which may be too new)
export PYO3_PYTHON := $(CURDIR)/$(PYTHON)

# Configuration directory (optional, uses server default if not set)
CONFIG_DIR ?=

# Common environment for run targets
SITE_PACKAGES = $(shell $(PYTHON) -c "import site; print(site.getsitepackages()[0])")
RUN_ENV = PYTHONPATH=$(CURDIR)/crates/ha-py-ext/python:$(SITE_PACKAGES) \
	HA_FRONTEND_PATH=$(SITE_PACKAGES)/hass_frontend \
	HA_COMPONENTS_PATH=$(CURDIR)/vendor/ha-core/homeassistant/components \
	$(if $(CONFIG_DIR),HA_CONFIG_DIR=$(CONFIG_DIR))

# Default target
.DEFAULT_GOAL := help

##@ Build

.PHONY: build
build: ## Build all crates in debug mode
	"$(BOXINGTON)/cargo" build --workspace

.PHONY: build-release
build-release: ## Build all crates in release mode
	"$(BOXINGTON)/cargo" build --workspace --release

.PHONY: build-wheel
build-wheel: $(VENV_STAMP) ## Build Python wheel (Mode 1: extension)
	cd crates/ha-py-ext && $(CURDIR)/$(MATURIN) build --release

.PHONY: build-wheel-debug
build-wheel-debug: $(VENV_STAMP) ## Build Python wheel in debug mode
	cd crates/ha-py-ext && $(CURDIR)/$(MATURIN) build

##@ Check & Lint

.PHONY: check
check: ## Check all crates for errors without building
	"$(BOXINGTON)/cargo" check --workspace

.PHONY: check-all
check-all: build test-rust lint ## Run ALL checks (build + test + lint)
	@echo "All checks passed."

.PHONY: clippy
clippy: $(VENV_STAMP) ## Run clippy linter on all crates
	"$(BOXINGTON)/cargo" clippy --workspace --all-targets -- -D warnings

.PHONY: fmt
fmt: ## Format all code with rustfmt
	"$(BOXINGTON)/cargo" fmt --all

.PHONY: fmt-check
fmt-check: ## Check if code is formatted correctly
	"$(BOXINGTON)/cargo" fmt --all -- --check

.PHONY: lint
lint: lint-static fmt-check clippy ## Run all local and CI linters

.PHONY: lint-makefile
lint-makefile: ## Check Makefile targets are alphabetized within sections
	@awk '/^##@/ { section=$$0; delete targets; n=0 } \
	     /^\.PHONY:/ { target=$$2; if (n>0 && target<targets[n]) { \
	         print "Error: " target " should come before " targets[n] " in section: " section; \
	         exit 1 } \
	       n++; targets[n]=target }' $(MAKEFILE_LIST) && echo "Makefile targets are alphabetized"

.PHONY: lint-project
lint-project: ## Check first-party Markdown, Python, workflows, shell, TypeScript and ordering
	@cmp -s scripts/lint-requirements.txt $(VENV)/lint-requirements.txt || { echo "Lint tools missing or outdated. Run make setup."; exit 1; }
	@bun --no-install scripts/lint-project.ts "$(VENV_BIN)"

.PHONY: lint-static
lint-static: lint-makefile lint-project ## Check project files without compiling Rust

##@ Development

.PHONY: clean
clean: ## Remove build artifacts
	"$(BOXINGTON)/cargo" clean
	@# Remove installed Python extension (ha_core_rs wheel)
	@if [ -d "$(VENV)/lib" ]; then \
		rm -rf $(VENV)/lib/python*/site-packages/ha_core_rs* $(VENV)/lib/python*/site-packages/ha_py_bridge* $(VENV)/lib/python*/site-packages/ha_py_ext*; \
	fi

.PHONY: clean-all
clean-all: clean ## Remove build artifacts and Python venv
	rm -rf $(VENV)

.PHONY: dev
dev: fmt clippy test ## Run all development checks (format, lint, test)

.PHONY: install-dev
install-dev: $(VENV_STAMP) ## Install Python extension in development mode
	cd crates/ha-py-ext && $(CURDIR)/$(MATURIN) develop

.PHONY: run
run: $(VENV_STAMP) ## Run the Home Assistant server
	$(RUN_ENV) "$(BOXINGTON)/cargo" run --bin homeassistant --features python

.PHONY: run-release
run-release: $(VENV_STAMP) ## Run the Home Assistant server in release mode
	$(RUN_ENV) "$(BOXINGTON)/cargo" run --bin homeassistant --features python --release

.PHONY: setup
setup: setup-lint ## Prepare offline lint and enable the Git hook
	git config core.hooksPath .githooks
	@echo "Pre-commit checks staged files offline. Tests run separately."

.PHONY: setup-lint
setup-lint: setup-rust $(VENV_STAMP) ## Install pinned lint tools and cache Rust dependencies
	@test "$$(bun --version)" = "1.5.0" || { echo "Install Bun 1.5.0"; exit 1; }
	@$(PYTHON) -m pip install --disable-pip-version-check --no-deps -r scripts/lint-requirements.txt
	cp scripts/lint-requirements.txt $(VENV)/lint-requirements.txt
	"$(BOXINGTON)/cargo" fetch

.PHONY: setup-rust
setup-rust: ## Install the workspace toolchain and components before any build
	rustup toolchain install --no-self-update

.PHONY: watch
watch: ## Watch for changes and rebuild (requires cargo-watch)
	"$(BOXINGTON)/cargo" watch -x 'build --workspace'

##@ Documentation

.PHONY: doc
doc: ## Generate documentation for all crates
	"$(BOXINGTON)/cargo" doc --workspace --no-deps

.PHONY: doc-open
doc-open: ## Generate and open documentation in browser
	"$(BOXINGTON)/cargo" doc --workspace --no-deps --open

##@ Help

.PHONY: help
help: ## Display this help message
	@awk 'BEGIN {FS = ":.*##"; printf "\nUsage:\n  make \033[36m<target>\033[0m\n"} /^[a-zA-Z_-]+:.*?##/ { printf "  \033[36m%-20s\033[0m %s\n", $$1, $$2 } /^##@/ { printf "\n\033[1m%s\033[0m\n", substr($$0, 5) } ' $(MAKEFILE_LIST)

##@ Python

.PHONY: setup-venv
setup-venv: $(VENV_STAMP) ## Create Python virtual environment with tools

##@ HA Test Environment
# Setup and manage HA test instances

.PHONY: ha-install-deps
ha-install-deps: $(VENV_STAMP) ## Install Home Assistant Python dependencies
	$(VENV_BIN)/pip install -c vendor/ha-core/homeassistant/package_constraints.txt \
		-r vendor/ha-core/requirements_all.txt

.PHONY: ha-setup
ha-setup: ha-install-deps ## Setup HA compatibility test environment
	./tests/ha_compat/setup.sh

.PHONY: ha-start
ha-start: ## Start HA test instance in Docker
	$(MAKE) -f tests/Makefile ha-start

.PHONY: ha-status
ha-status: ## Check status of HA test instance
	$(MAKE) -f tests/Makefile ha-status

.PHONY: ha-stop
ha-stop: ## Stop HA test instance
	$(MAKE) -f tests/Makefile ha-stop

##@ Testing

.PHONY: test
test: test-rust test-python test-integration test-ha-compat ## Run ALL tests (Rust + Python + integration)

.PHONY: test-compare
test-compare: ## Run API comparison tests against Python HA (requires Docker)
	$(MAKE) -f tests/Makefile compare

.PHONY: test-ha-compat
test-ha-compat: verify-python ## Verify the complete mixed HA suite
	$(PYTHON) -m unittest discover -s tests/ha_compat -p test_completion.py
	$(PYTHON) tests/ha_compat/run_tests.py --all -v

.PHONY: test-integration
test-integration: build $(VENV_STAMP) ## Run WebSocket API integration tests (starts Rust server automatically)
	$(VENV_BIN)/pytest tests/integration/ -v

.PHONY: test-lint
test-lint: ## Test lint diagnostics and real Git commits
	bun test scripts/boxington.test.ts scripts/lint-project.test.ts scripts/pre-commit.test.ts

.PHONY: test-python
test-python: verify-python ## Run all Python tests (shim + PyO3 extension + bridge)
	$(VENV_BIN)/pytest crates/ha-py-bridge/tests/python/ -v
	$(VENV_BIN)/pytest crates/ha-py-ext/python/tests/ -v

.PHONY: test-rust
test-rust: test-rust-workspace test-rust-bridge ## Run all Rust tests, including the mixed bridge

.PHONY: test-rust-bridge
test-rust-bridge: verify-python ## Run Rust tests that embed Python and need vendored HA
	$(RUN_ENV) "$(BOXINGTON)/cargo" test -p ha-py-bridge --features py_bridge --lib -- --test-threads=1

.PHONY: test-rust-workspace
test-rust-workspace: $(VENV_STAMP) ## Run workspace tests without the Python bridge
	$(RUN_ENV) "$(BOXINGTON)/cargo" test --workspace --exclude ha-py-bridge --exclude ha-py-ext
	$(RUN_ENV) "$(BOXINGTON)/cargo" test -p ha-automation --test compat_test
	$(RUN_ENV) "$(BOXINGTON)/cargo" test -p ha-script --test compat_test

.PHONY: verify-python
verify-python: install-dev ## Check the actual extension and shim imports before running mixed tests
	@$(PYTHON) -P -c 'from importlib.machinery import ExtensionFileLoader; \
		from pathlib import Path; import sys, sysconfig, ha_core_rs, homeassistant.core; \
		ext = Path(ha_core_rs.__file__).resolve(); shim = Path(homeassistant.core.__file__).resolve(); \
		print(f"Extension: {ext}\nShim: {shim}"); \
		(isinstance(ha_core_rs.__loader__, ExtensionFileLoader) and ext.parent == Path(sysconfig.get_path("platlib")).resolve()) or sys.exit("Wrong native extension"); \
		shim == Path("crates/ha-py-ext/python/homeassistant/core.py").resolve() or sys.exit("Wrong HA shim"); \
		homeassistant.core.State is ha_core_rs.State or sys.exit("Missing Rust State binding")'

##@ Utilities

.PHONY: score
score: ## Run score (0-100) against quality gates
	@python3 scripts/score.py --summary

.PHONY: tree
tree: ## Display dependency tree
	"$(BOXINGTON)/cargo" tree --workspace

.PHONY: update
update: ## Update dependencies
	"$(BOXINGTON)/cargo" update

# Internal targets (not shown in help)

$(VENV_STAMP):
	$(PYTHON_BIN) -m venv $(VENV)
	$(VENV_BIN)/pip install --upgrade pip
	$(VENV_BIN)/pip install maturin pytest pytest-asyncio aiohttp
	touch $(VENV_STAMP)

##@ Stock Home Assistant

.PHONY: reference-check
reference-check: ## Verify the pinned stock HA tests in a temporary environment
	rm -f reference-result.json
	bun test reference/check.test.ts reference/strict/judge.test.ts reference/strict/policy.test.ts
	bun reference/check.ts

.PHONY: reference-strict
reference-strict: ## Run unchanged HA tests against an isolated Rust commit (CANDIDATE=checkout)
	rm -f strict-result.json
	$(MAKE) reference-check
	bun reference/strict/run.ts "$(or $(CANDIDATE),.)"

.PHONY: reference-strict-batch
reference-strict-batch: ## Prove a pinned batch (BATCH=units, template, scaling, unit-system or conditions; CANDIDATE=checkout)
	bun reference/strict/batch/run.ts --suite "$(or $(BATCH),units)" --candidate "$(or $(CANDIDATE),.)" --output "$(or $(BATCH_RESULT),strict-batch-result.json)" $(if $(STOCK_TRACE),--stock-trace "$(STOCK_TRACE)") $(if $(UPSTREAM),--upstream "$(UPSTREAM)")

.PHONY: reference-watch
reference-watch: ## Compare stable HA with new releases and the development branch
	bun test reference/watch.test.ts
	bun reference/watch.ts
