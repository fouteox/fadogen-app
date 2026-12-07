#!/usr/bin/env bash
# What `make verify` needs on a Debian or Ubuntu machine that has none of it:
# a Claude Code cloud session, which runs `all` from its SessionStart hook,
# and the Linux jobs of ci.yml and vm-benches.yml, which run `system`. One
# list for all of them, so a package added for CI reaches the sessions too.
#
#   scripts/prerequisites.sh resources  the stub resources alone, for a
#                                       machine without apt
#   scripts/prerequisites.sh system     system packages and stub resources
#   scripts/prerequisites.sh all        system, then the Rust components, a
#                                       check of the toolchains and the
#                                       frontend dependencies
#
# Idempotent: each step looks before it acts, and a run on a ready machine
# takes about a second. Apart from system packages and Rust components it
# writes only inside the repository, and in the caches of the package
# managers it runs. Commands print their output only when they fail, so the
# hook adds a few lines to a session and not an apt log.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

# The build dependencies of Tauri on Linux, the tools the Rust tests call,
# and Podman for the container benches of ci.yml.
PACKAGES=(
  libwebkit2gtk-4.1-dev
  libappindicator3-dev
  librsvg2-dev
  patchelf
  libcap2-bin
  podman
  xdg-utils
  zsh
)

# Runs a command and shows its output only if it fails.
quietly() {
  local output
  if ! output="$("$@" 2>&1)"; then
    printf '%s\n' "$output" >&2
    return 1
  fi
}

as_root() {
  if [ "$(id -u)" -eq 0 ]; then "$@"; else sudo "$@"; fi
}

install_system_packages() {
  local missing=() package
  for package in "${PACKAGES[@]}"; do
    if ! dpkg-query -W -f='${Status}' "$package" 2>/dev/null | grep -q '^install ok installed$'; then
      missing+=("$package")
    fi
  done
  if [ "${#missing[@]}" -eq 0 ]; then
    echo "prerequisites: system packages present"
    return
  fi

  echo "prerequisites: installing ${missing[*]}"
  # Mirrors fail often enough that a single attempt would turn a run red on
  # infrastructure rather than on the code, and they also stall: a request
  # that stops answering held a silent apt-get until the job timed out, so
  # the loop never retried (issue #450). Each request now gives up after 30
  # seconds and is retried, a lock held by the runner's own apt timers is
  # waited for, and each attempt only fetches, under a bound of its own, so a
  # killed attempt never interrupts dpkg.
  local apt=(apt-get -o Acquire::Retries=3 -o Acquire::http::Timeout=30
    -o Acquire::https::Timeout=30 -o DPkg::Lock::Timeout=120)
  local attempt fetched=
  for attempt in 1 2 3; do
    if quietly as_root timeout 120 "${apt[@]}" update &&
      quietly as_root timeout 360 "${apt[@]}" install -y --download-only "${missing[@]}"; then
      fetched=1
      break
    fi
    echo "prerequisites: apt-get failed or stalled, attempt ${attempt} of 3" >&2
    if [ "$attempt" -lt 3 ]; then sleep 10; fi
  done
  if [ -z "$fetched" ]; then
    echo "prerequisites: apt-get failed after 3 attempts" >&2
    return 1
  fi
  # From the cache the loop filled. The cloud session image writes its own
  # /etc/zsh/zshrc, and dpkg stops on a changed configuration file to ask,
  # which nobody can answer here: the options keep the file already there.
  quietly as_root env DEBIAN_FRONTEND=noninteractive "${apt[@]}" install -y \
    -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold "${missing[@]}"
}

# tauri.conf.json bundles globs of src-tauri/resources/, which is gitignored
# and filled by `vp run setup:binaries`. tauri-build fails every cargo
# command when a glob matches nothing, and only reads the names, so empty
# files stand in for the binaries. A file already there, a real binary from
# setup:binaries included, is left as it is: touching it would make
# tauri-build run again.
stub_bundled_resources() {
  local resources=src-tauri/resources name
  mkdir -p "$resources/licenses"
  if ! compgen -G "$resources/php-*.*" >/dev/null; then
    : >"$resources/php-ci.placeholder"
  fi
  for name in caddy cloudflared cacert.pem mailpit composer.phar fadogen-shim; do
    if [ ! -e "$resources/$name" ]; then
      : >"$resources/$name"
    fi
  done
  echo "prerequisites: bundled resources present"
}

# `make check` runs clippy and rustfmt, which a minimal rustup profile leaves
# out.
add_rust_components() {
  local missing=()
  cargo clippy --version >/dev/null 2>&1 || missing+=(clippy)
  cargo fmt --version >/dev/null 2>&1 || missing+=(rustfmt)
  if [ "${#missing[@]}" -gt 0 ]; then
    echo "prerequisites: adding the Rust components ${missing[*]}"
    quietly rustup component add "${missing[@]}"
  fi
}

# Toolchains are not installed here: the session image and the setup actions
# of the workflows provide them. A missing one is named with where it comes
# from, and the run fails after every other step.
check_toolchains() {
  local absent=0 pinned found
  if ! command -v cargo >/dev/null; then
    echo "prerequisites: cargo is missing, see https://rustup.rs" >&2
    absent=1
  fi
  if ! command -v uv >/dev/null; then
    echo "prerequisites: uv is missing, see https://docs.astral.sh/uv/getting-started/installation/" >&2
    absent=1
  fi
  if ! command -v go >/dev/null; then
    echo "prerequisites: go is missing, see https://go.dev/doc/install" >&2
    absent=1
  fi
  # package.json pins Bun through packageManager, and the workflows install
  # that exact version. Another one still runs, so it is only reported.
  pinned="$(sed -n 's/.*"packageManager": *"bun@\([^"]*\)".*/\1/p' package.json)"
  if ! command -v bun >/dev/null; then
    echo "prerequisites: bun $pinned is missing, see https://bun.sh/docs/installation" >&2
    absent=1
  elif found="$(bun --version)" && [ "$found" != "$pinned" ]; then
    echo "prerequisites: bun $found runs here, package.json pins $pinned" >&2
  fi
  return "$absent"
}

# vp lives in these dependencies, so nothing can go through it yet: the
# bootstrap exception of AGENTS.md. The digest of what decides the install
# is kept inside node_modules, so it goes away with the packages it vouches
# for.
install_frontend_dependencies() {
  local digest=node_modules/.prerequisites.sha256
  if sha256sum --check --status "$digest" 2>/dev/null; then
    echo "prerequisites: frontend dependencies present"
    return
  fi
  rm -f "$digest"
  echo "prerequisites: installing the frontend dependencies"
  quietly bun install --frozen-lockfile
  sha256sum package.json bun.lock scripts/prerequisites.sh >"$digest"
}

case "${1:-all}" in
  resources)
    stub_bundled_resources
    ;;
  system)
    install_system_packages
    stub_bundled_resources
    ;;
  all)
    install_system_packages
    stub_bundled_resources
    toolchains=0
    check_toolchains || toolchains=$?
    if command -v cargo >/dev/null; then add_rust_components; fi
    if command -v bun >/dev/null; then install_frontend_dependencies; fi
    exit "$toolchains"
    ;;
  *)
    echo "usage: $0 [resources|system|all]" >&2
    exit 2
    ;;
esac
