DEV_ID := app.fadogen.app.dev

UNAME := $(shell uname -s)
ifeq ($(UNAME),Darwin)
  DEV_DIR := $(HOME)/Library/Application Support/$(DEV_ID)
else
  DEV_DIR := $(HOME)/.local/share/$(DEV_ID)
endif

# The app keeps every credential in one keychain entry, service DEV_ID and
# account "credentials", see src-tauri/src/infra/keychain.rs. It outlives the
# data directory, so a reset deletes it too.
KEYCHAIN_ACCOUNT := credentials

# Where the disposable VM qualification writes its logs.
VM_LOGS ?= /tmp/fadogen-deployment-qualification

# The distribution of the Linux code bench, debian, fedora, ubuntu or
# ubuntu-desktop, and its logs.
LINUX_BENCH_DISTRO ?= debian
LINUX_BENCH_LOGS ?= /tmp/fadogen-linux-code-bench

.DEFAULT_GOAL := help

.PHONY: help verify check check-rust check-front check-go test test-rust test-services test-front test-python \
	test-go fixtures test-generation test-containers test-vm test-linux-bench reset

help:
	@echo "make test              Every test that runs unattended on any machine"
	@echo "make fixtures          Download the service builds the benches need"
	@echo "make check             Formatting, lints and type checks"
	@echo "make verify            check + test, what CI runs"
	@echo ""
	@echo "make test-generation   A Laravel project through the real Composer, needs the network"
	@echo "make test-containers   Pinned database images, creates containers on this host"
	@echo "make test-vm           Deployment through a disposable Incus VM, ~20 minutes"
	@echo "make test-linux-bench  The Container mode code on a disposable Linux Incus VM, ~40 minutes"
	@echo "                       LINUX_BENCH_DISTRO=debian, fedora, ubuntu or ubuntu-desktop"
	@echo ""
	@echo "make reset             Delete the dev application data and keychain entry"

# Nothing here needs a service installed, a container engine or a VM.
test: test-rust test-services test-front test-python test-go

test-rust:
	cd src-tauri && cargo test --workspace --locked

# Fetches each service's own build on first run, caching it under
# src-tauri/.fixtures; every instance these start is temporary and loopback-only.
# One at a time: each test starts a server and takes ports, and a Garage racing
# a Typesense startup can exceed the ten seconds its own readiness wait allows.
test-services:
	cd src-tauri && FADOGEN_SERVICE_FIXTURES=1 FADOGEN_DISPOSABLE_TYPESENSE_TESTS=1 FADOGEN_DISPOSABLE_GARAGE_TESTS=1 \
		cargo test --locked --lib native_services_tests -- --ignored --test-threads=1
	cd src-tauri && cargo test --locked --lib native_site_tests -- --ignored
	cd src-tauri && cargo test --locked --lib native_serving_tests -- --ignored

test-front:
	vp exec bun test

# The provisioning tests, in the environment pyproject.toml and uv.lock pin, the
# one the Production proxy workflow uses. uv builds it under .venv on the first
# run and reuses it offline afterwards. The code they cover runs on a POSIX
# controller and imports fcntl, so native Windows skips them.
ifeq ($(OS),Windows_NT)
test-python:
	@echo "test-python: skipped on native Windows, the provisioning code is POSIX-only"
else
test-python:
	uv run --locked python -m unittest discover -s scripts/tests -p 'test_*.py'
	uv run --locked python -m unittest discover -s src-tauri/src/domain/servers/deployment -p 'test_*.py'
endif

# The notices tool of the bundled Go programs. Its tests build a binary from
# testdata and serve its dependency from a file:// module proxy, so they need
# Go and no network once the module's own dependencies are downloaded.
test-go:
	cd tools/go-notices && go test ./...

# Pre-fills src-tauri/.fixtures, the Python environment and the dependencies of
# the Go notices tool so `make test` runs offline afterwards, and fails if a
# published archive stops matching the checksum of its metadata.
fixtures:
	cd src-tauri && FADOGEN_SERVICE_FIXTURES=1 \
		cargo test --locked --lib published_service_builds_land_in_the_fixture_cache -- --ignored --nocapture
ifneq ($(OS),Windows_NT)
	uv sync --locked
endif
	cd tools/go-notices && go mod download

# Runs the app's own Laravel pipeline against the published PHP and Composer,
# in a temporary directory. `make test` leaves it out because it needs the
# network on every run. See docs/testing/real-generation.md.
test-generation:
	cd src-tauri && FADOGEN_DISPOSABLE_GENERATION_TESTS=1 \
		cargo test --locked --lib real_generation_tests -- --ignored --nocapture

check: check-rust check-front check-go

check-rust:
	cd src-tauri && cargo fmt --check
	cd src-tauri && cargo clippy --workspace --all-targets --locked -- -D warnings

check-front:
	vp exec tsc --noEmit
	vp run typecheck:tests
	vp run typecheck:scripts
	vp run typecheck:e2e
	vp exec tsc -p tsconfig.node.json --noEmit
	vp run lint
	vp run format:check

# gofmt from the toolchain go.mod selects, not whichever one is first on PATH.
check-go:
	cd tools/go-notices && test -z "$$("$$(go env GOROOT)/bin/gofmt" -l .)" || \
		{ echo "gofmt would rewrite:"; "$$(go env GOROOT)/bin/gofmt" -l .; exit 1; }
	cd tools/go-notices && go vet ./...

verify: check test

# Real database images on the host's Podman: meant for a disposable runner,
# which is why `make test` leaves it out. See docs/testing/container-database-reconciliation.md.
test-containers:
	cd src-tauri && FADOGEN_DISPOSABLE_DATABASE_TESTS=1 \
		cargo test --locked --lib pinned_images_reconcile_credentials_without_losing_data -- --ignored --nocapture

# The two VM benches need Incus with KVM, which scripts/testing/setup-incus-host.sh
# prepares on an x64 Linux host. The VM benches workflow runs both on a
# GitHub-hosted runner, where nothing else has to be installed.

# Creates a disposable Debian VM and runs the deployment path through it.
# See docs/testing/deployment-vm.md.
test-vm:
	python3 scripts/testing/qualify-deployment-vm.py --output $(VM_LOGS)

# Creates a disposable Debian, Fedora or Ubuntu 26.04 VM and drives the
# Container mode of the crate on it.
# See docs/testing/container-mode-linux-code-bench.md.
test-linux-bench:
	bash scripts/testing/bench-linux-code.sh $(LINUX_BENCH_DISTRO) $(LINUX_BENCH_LOGS)

reset:
	rm -rf "$(DEV_DIR)/"
	@echo "Application data deleted (dev)"
ifeq ($(UNAME),Darwin)
	@if security find-generic-password -s "$(DEV_ID)" -a "$(KEYCHAIN_ACCOUNT)" >/dev/null 2>&1; then \
		security delete-generic-password -s "$(DEV_ID)" -a "$(KEYCHAIN_ACCOUNT)" >/dev/null && \
		echo "Keychain entry deleted (dev)"; \
	else \
		echo "No keychain entry (dev)"; \
	fi
else
	@command -v secret-tool >/dev/null 2>&1 || { \
		echo "secret-tool is missing: the Secret Service entry $(DEV_ID) / $(KEYCHAIN_ACCOUNT) is left in place"; \
		exit 1; \
	}
	@# clear skips locked items, so the search unlocks them first. Only the
	@# last search decides: it fails when the Secret Service does not answer,
	@# and it still lists the entry, locked or not, when the entry survived.
	@secret-tool search --unlock service "$(DEV_ID)" username "$(KEYCHAIN_ACCOUNT)" >/dev/null 2>&1; \
	secret-tool clear service "$(DEV_ID)" username "$(KEYCHAIN_ACCOUNT)" 2>/dev/null; \
	if ! remaining="$$(secret-tool search service "$(DEV_ID)" username "$(KEYCHAIN_ACCOUNT)" 2>/dev/null)"; then \
		echo "The Secret Service did not answer: the entry $(DEV_ID) / $(KEYCHAIN_ACCOUNT) may be left in place"; \
		exit 1; \
	fi; \
	if [ -n "$$remaining" ]; then \
		echo "The Secret Service entry $(DEV_ID) / $(KEYCHAIN_ACCOUNT) is still there: unlock its collection and retry"; \
		exit 1; \
	fi; \
	echo "Secret Service entry deleted (dev)"
endif
