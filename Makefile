DEV_ID := app.fadogen.app.dev

UNAME := $(shell uname -s)
ifeq ($(UNAME),Darwin)
  DEV_DIR := $(HOME)/Library/Application Support/$(DEV_ID)
else
  DEV_DIR := $(HOME)/.local/share/$(DEV_ID)
endif

# Where the disposable VM qualification writes its logs.
VM_LOGS ?= /tmp/fadogen-deployment-qualification

# The distribution of the Linux code bench, debian or fedora, and its logs.
LINUX_BENCH_DISTRO ?= debian
LINUX_BENCH_LOGS ?= /tmp/fadogen-linux-code-bench

# The Python runtime of the provisioning tests, pinned like the Production proxy
# workflow pins it, and kept with the other test caches. ansible-core 2.21 needs
# Python 3.12 or newer: point PYTHON at one when python3 is older.
PYTHON ?= python3
PYTHON_TESTS_VENV := src-tauri/.fixtures/python-tests
ANSIBLE_CORE_PIN := ansible-core==2.21.0

.DEFAULT_GOAL := help

.PHONY: help verify check check-rust check-front test test-rust test-services test-front test-python \
	python-tests-venv fixtures test-generation test-containers test-vm test-linux-bench reset

help:
	@echo "make test              Every test that runs unattended on any machine"
	@echo "make fixtures          Download the service builds the benches need"
	@echo "make check             Formatting, lints and type checks"
	@echo "make verify            check + test, what CI runs"
	@echo ""
	@echo "make test-generation   A Laravel project through the real Composer, needs the network"
	@echo "make test-containers   Pinned database images, creates containers on this host"
	@echo "make test-vm           Deployment through a disposable Tart VM, ~20 minutes"
	@echo "make test-linux-bench  The Container mode code on a disposable Linux Tart VM, ~40 minutes"
	@echo ""
	@echo "make reset             Delete the dev application data"

# Nothing here needs a service installed, a container engine or a VM.
test: test-rust test-services test-front test-python

test-rust:
	cd src-tauri && cargo test --workspace --locked

# Fetches each service's own build on first run, caching it under
# src-tauri/.fixtures; every instance these start is temporary and loopback-only.
# One at a time: each test starts a server and takes ports, and a Garage racing
# a Typesense startup can exceed the ten seconds its own readiness wait allows.
test-services:
	cd src-tauri && FADOGEN_SERVICE_FIXTURES=1 FADOGEN_DISPOSABLE_TYPESENSE_TESTS=1 FADOGEN_DISPOSABLE_GARAGE_TESTS=1 \
		cargo test --locked --lib native_services_tests -- --ignored --test-threads=1

test-front:
	vp exec bun test

# The provisioning tests the Production proxy workflow runs. The code they cover
# runs on a POSIX controller and imports fcntl, so native Windows skips them.
ifeq ($(OS),Windows_NT)
test-python:
	@echo "test-python: skipped on native Windows, the provisioning code is POSIX-only"
else
test-python: python-tests-venv
	$(PYTHON_TESTS_VENV)/bin/python -m unittest discover -s scripts/tests -p 'test_*.py'
	$(PYTHON_TESTS_VENV)/bin/python -m unittest discover -s src-tauri/src/domain/servers/deployment -p 'test_*.py'
endif

# Built on the first run and rebuilt only when the pin or the interpreter
# changes, or when the venv no longer starts, so later runs stay offline. The
# interpreter is named by its resolved path, version and architecture.
python-tests-venv:
	@$(PYTHON) -c 'import sys; sys.exit(sys.version_info < (3, 12))' || { \
		echo "$(ANSIBLE_CORE_PIN) needs Python 3.12 or newer, $(PYTHON) is $$($(PYTHON) --version 2>&1)." >&2; \
		echo "Run make with PYTHON set to a newer interpreter, for example PYTHON=python3.12." >&2; \
		exit 1; }
	@want="$(ANSIBLE_CORE_PIN) $$($(PYTHON) -c 'import os, platform, sys; print(os.path.realpath(sys.executable), platform.python_version(), platform.machine())')"; \
	if [ "$$(cat $(PYTHON_TESTS_VENV)/.pin 2>/dev/null)" != "$$want" ] || \
		! $(PYTHON_TESTS_VENV)/bin/python -c '' 2>/dev/null; then \
		rm -rf $(PYTHON_TESTS_VENV) && \
		$(PYTHON) -m venv $(PYTHON_TESTS_VENV) && \
		$(PYTHON_TESTS_VENV)/bin/pip install --quiet --disable-pip-version-check $(ANSIBLE_CORE_PIN) && \
		echo "$$want" > $(PYTHON_TESTS_VENV)/.pin; \
	fi

# Pre-fills src-tauri/.fixtures so `make test` runs offline afterwards, and
# fails if a published archive stops matching the checksum of its metadata.
ifeq ($(OS),Windows_NT)
fixtures:
else
fixtures: python-tests-venv
endif
	cd src-tauri && FADOGEN_SERVICE_FIXTURES=1 \
		cargo test --locked --lib published_service_builds_land_in_the_fixture_cache -- --ignored --nocapture

# Runs the app's own Laravel pipeline against the published PHP and Composer,
# in a temporary directory. `make test` leaves it out because it needs the
# network on every run. See docs/testing/real-generation.md.
test-generation:
	cd src-tauri && FADOGEN_DISPOSABLE_GENERATION_TESTS=1 \
		cargo test --locked --lib real_generation_tests -- --ignored --nocapture

check: check-rust check-front

check-rust:
	cd src-tauri && cargo fmt --check
	cd src-tauri && cargo clippy --workspace --all-targets --locked -- -D warnings

check-front:
	vp exec tsc --noEmit
	vp run typecheck:tests
	vp run typecheck:scripts
	vp exec tsc -p tsconfig.node.json --noEmit
	vp run lint
	vp run format:check

verify: check test

# Real database images on the host's Podman: meant for a disposable runner,
# which is why `make test` leaves it out. See docs/testing/container-database-reconciliation.md.
test-containers:
	cd src-tauri && FADOGEN_DISPOSABLE_DATABASE_TESTS=1 \
		cargo test --locked --lib pinned_images_reconcile_credentials_without_losing_data -- --ignored --nocapture

# Clones a disposable Debian VM and runs the deployment path through it. Needs
# Tart and macOS local network access. See docs/testing/deployment-tart.md.
test-vm:
	python3 scripts/testing/qualify-deployment-tart.py --output $(VM_LOGS)

# Clones a disposable Debian or Fedora VM and drives the Container mode of the
# crate on it. Needs Tart and macOS local network access.
# See docs/testing/container-mode-linux-code-bench.md.
test-linux-bench:
	bash scripts/testing/bench-linux-code.sh $(LINUX_BENCH_DISTRO) $(LINUX_BENCH_LOGS)

reset:
	rm -rf "$(DEV_DIR)/"
	@echo "Application data deleted (dev)"
