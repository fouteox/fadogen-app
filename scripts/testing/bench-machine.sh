#!/bin/bash
# Runs Fadogen's own Container mode code against a disposable Podman Machine
# of macOS (issues #235 and #236).
#
# Usage: bench-machine.sh crash <libkrun|applehv> <new log directory>
#        bench-machine.sh upgrade <old Podman version> <new log directory>
#
# `crash` kills the VM under a running pod, under a switch gesture and under
# a data copy. `upgrade` creates the Machine with an older Podman client,
# then drives it with the installed one, then recreates it.
#
# Podman is isolated under a root of its own: XDG_CONFIG_HOME, XDG_DATA_HOME
# and TMPDIR point inside it, so no Machine of the user is ever listed,
# started or written to, and the root is deleted on the way out with the
# Machine it holds. The native builds the app installs under
# /Users/Shared/Fadogen are put back as they were found. Builds no Tauri app:
# the crate's ignored bench tests run under `cargo test --lib`. See
# docs/testing/podman-machine-crash-and-upgrade.md.
set -euo pipefail

scenario=$1
arg=$2
logs=$3
repo=$(cd "$(dirname "$0")/../.." && pwd)
steps=$repo/scripts/testing/machine-bench
case $scenario in
  crash) case $arg in libkrun | applehv) ;; *) echo "unknown provider: $arg" >&2; exit 2 ;; esac ;;
  upgrade) ;;
  *) echo "unknown scenario: $scenario" >&2; exit 2 ;;
esac
mkdir "$logs"
export FMB_REPO=$repo
FMB_ROOT=$HOME/fadogen-machine-bench-$(uuidgen | tr 'A-Z' 'a-z' | cut -c1-6)
export FMB_ROOT
FMB_TMP=$(mktemp -d /tmp/fmb.XXXX)
export FMB_TMP
mkdir -p "$FMB_ROOT/config/containers" "$FMB_ROOT/data" "$FMB_ROOT/app/bin" "$FMB_ROOT/Sites" "$FMB_ROOT/shared-backup"
touch "$FMB_ROOT/data/fadogen-machine-bench"
shared=/Users/Shared/Fadogen
natives="mariadb/12 redis/8"

# The native builds this bench may install where the user's app keeps its
# own: whatever is there is copied aside, and put back on the way out.
find "$shared" -maxdepth 2 2>/dev/null | sort >"$FMB_ROOT/shared-before.txt" || true
for native in $natives; do
  if [ -e "$shared/$native" ]; then
    mkdir -p "$FMB_ROOT/shared-backup/$(dirname "$native")"
    cp -a "$shared/$native" "$FMB_ROOT/shared-backup/$native"
  fi
done

cleanup() {
  set +e
  # A bench that fails is measured by hand before its Machine goes: it is
  # held for as long as the file FADOGEN_MACHINE_BENCH_HOLD names exists.
  if [ -n "${FADOGEN_MACHINE_BENCH_HOLD:-}" ] && [ -e "$FADOGEN_MACHINE_BENCH_HOLD" ]; then
    echo "Holding $FMB_ROOT: FMB_ROOT=$FMB_ROOT FMB_TMP=$FMB_TMP FMB_REPO=$FMB_REPO . $steps/env.sh"
    while [ -e "$FADOGEN_MACHINE_BENCH_HOLD" ]; do sleep 5; done
  fi
  touch "$FMB_ROOT/release"
  for _ in $(seq 1 30); do pgrep -f "machine_bench_holds_the_native_services" >/dev/null || break; sleep 2; done
  pkill -f "machine_bench_holds_the_native_services"
  pkill -f "$FMB_ROOT/app/bin/caddy"
  (
    . "$steps/env.sh"
    for provider in libkrun applehv; do
      CONTAINERS_MACHINE_PROVIDER=$provider podman machine rm -f podman-machine-default >/dev/null 2>&1
    done
  )
  pkill -9 -f "(krunkit|vfkit|gvproxy).*($FMB_ROOT|$FMB_TMP)"
  for native in $natives; do
    rm -rf "${shared:?}/$native"
    if [ -e "$FMB_ROOT/shared-backup/$native" ]; then
      cp -a "$FMB_ROOT/shared-backup/$native" "$shared/$native"
    fi
  done
  # Anything else the app added beside the user's own builds.
  find "$shared" -maxdepth 2 2>/dev/null | sort >"$FMB_ROOT/shared-after.txt"
  comm -13 "$FMB_ROOT/shared-before.txt" "$FMB_ROOT/shared-after.txt" | sort -r | while read -r added; do
    rm -rf "$added"
  done
  find "$shared" -maxdepth 2 2>/dev/null | sort | diff "$FMB_ROOT/shared-before.txt" - >/dev/null &&
    echo "$shared is back as it was found" || echo "WARNING: $shared differs from what was found"
  chmod -R u+w "$FMB_ROOT" 2>/dev/null
  rm -rf "$FMB_ROOT" "$FMB_TMP"
  echo "Deleted the bench root and its Machine: $FMB_ROOT"
}
trap cleanup EXIT

# FADOGEN_MACHINE_BENCH_STOP_AFTER names a step after which the bench ends,
# with its Machine held for as long as FADOGEN_MACHINE_BENCH_HOLD exists.
step() {
  local title=$1
  echo "== $title"; shift; "$@" 2>&1 | tee -a "$logs/bench.log"
  if [ "${FADOGEN_MACHINE_BENCH_STOP_AFTER:-}" = "$title" ]; then
    echo "Stopped after: $title"
    exit 0
  fi
}
in_bench() { (. "$steps/env.sh" && eval "$1"); }
in_project() { (export BENCH_NAME=$1 && . "$steps/env.sh" && eval "$2"); }

# The Proxy local the launch pass starts, at the version the app bundles.
caddy=$(sed -n 's/.*"caddy": "\(.*\)".*/\1/p' "$repo/bundled-versions.json")
curl -fsSL "https://github.com/caddyserver/caddy/releases/download/v$caddy/caddy_${caddy}_mac_arm64.tar.gz" |
  tar xz -C "$FMB_ROOT/app/bin" caddy

if [ "$scenario" = crash ]; then
  export FMB_PROVIDER=$arg
else
  # The older client, from its own installer, with the helpers of its own
  # release: gvproxy, vfkit and krunkit as that version shipped them.
  curl -fsSL -o "$FMB_ROOT/podman-$arg.pkg" \
    "https://github.com/containers/podman/releases/download/v$arg/podman-installer-macos-arm64.pkg"
  pkgutil --expand-full "$FMB_ROOT/podman-$arg.pkg" "$FMB_ROOT/podman-$arg"
  # The payload root moved across releases, /opt/podman or podman alone.
  old_bin=$(dirname "$(find "$FMB_ROOT/podman-$arg" -path '*/bin/podman' -type f | head -1)")
  [ -x "$old_bin/podman" ] || { echo "no podman in the $arg installer" >&2; exit 1; }
  export FMB_PODMAN_BIN=$old_bin
  printf '[engine]\nhelper_binaries_dir = ["%s"]\n' "$old_bin" >"$FMB_ROOT/config/containers/containers.conf"
fi

step 'tests of the bench built' bash -c "cd '$repo/src-tauri' && cargo test --locked --lib --no-run 2>&1 | tail -1"
step 'the isolated Podman sees no Machine' in_bench 'command -v podman; podman --version; podman machine list'
step 'Machine created and started' in_bench 'podman machine init --now podman-machine-default 2>&1 | tail -3; podman version; podman info --format "{{.Host.CgroupManager}} {{.Host.Distribution.Distribution}} {{.Host.Distribution.Version}}"; podman machine inspect --format "{{.State}} {{.ConfigDir.Path}}"'
step 'the Engine is detected' in_bench 'bench_test machine_bench_detects_the_engine'
step 'native MariaDB 12 and Redis 8 held' in_bench '
  rm -f "$FADOGEN_MACHINE_BENCH_RELEASE"
  export FADOGEN_MACHINE_BENCH_NATIVES=mariadb:12:3306,redis:8:6379
  # The redirections belong to the subshell: one left on cargo alone keeps
  # the pipe to tee open, and the step never ends.
  (cd "$FMB_REPO/src-tauri" && exec nohup cargo test --locked --lib commands::services::mode::machine_bench_tests::machine_bench_holds_the_native_services -- --ignored --nocapture --exact) >"$FMB_ROOT/holder.log" 2>&1 </dev/null &
  for _ in $(seq 1 240); do grep -q "natives held\|panicked\|FAILED" "$FMB_ROOT/holder.log" && break; sleep 5; done
  grep "\[bench\] \(php\|native\|log\)\|panicked" "$FMB_ROOT/holder.log" | cut -c1-300
  grep -q "natives held" "$FMB_ROOT/holder.log"'
step 'project benchmaria seeded natively' bash "$steps/project.sh" benchmaria
step 'enter' in_bench 'FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_enters_the_container_mode'
step 'read and write from the pod' in_bench 'read_from_pod; curl -s -m 15 "http://127.0.0.1:$(pod_port)/bench/write/pod"; echo; read_from_pod; pod_reads; podman network inspect fadogen --format "{{.Options}}"'

if [ "$scenario" = crash ]; then
  step 'cut 1: the VM killed under a running pod' bash "$steps/kill-vm.sh"
  step 'cut 1: what the app reads during the cut' in_bench 'bench_test machine_bench_detects_the_engine; bench_test machine_bench_reads_the_status'
  step 'cut 1: the next launch' in_bench 'bench_test machine_bench_replays_the_launch_pass; app_quits; pod_reads; read_from_pod'

  step 'cut 2: the VM killed, then a switch gesture' bash "$steps/kill-vm.sh"
  step 'cut 2: switching the pod off during the cut' in_bench 'bench_test machine_bench_switches_the_pod_off; pod_reads'
  step 'cut 2: the next launch, then the pod switched back on' in_bench 'bench_test machine_bench_replays_the_launch_pass; app_quits; FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_enters_the_container_mode; write_right_after cut2; read_from_pod'

  # Issue #361: a switch-on without a copy answers once the database
  # accepts connections, so a write sent right after it lands.
  step 'switched off then on, written to at once' in_bench 'FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_switches_the_pod_off; FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_enters_the_container_mode; write_right_after rightafter; read_from_pod'

  # Issue #362: a member stopped behind the app while its pod runs. The
  # launch names it, then the developer's gesture brings it back.
  step 'a member stopped under a running pod' in_bench '
    podman machine ssh -- systemctl --user stop "fadogen-$FADOGEN_MACHINE_BENCH_NAME-db.service"
    bench_test machine_bench_replays_the_launch_pass; app_quits
    FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_enters_the_container_mode; write_right_after member; read_from_pod'

  # Issue #364: gvproxy killed alone, the VM left running. Podman still
  # reads the Machine running while every ssh is refused.
  step 'cut 4: gvproxy killed under a running VM' bash "$steps/kill-gvproxy.sh"
  step 'cut 4: the next launch' in_bench 'FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_replays_the_launch_pass; app_quits; podman machine ssh -- true && echo "ssh answers"; pod_reads; read_from_pod'

  rows=${FMB_BIG_ROWS:-600000}
  step 'cut 3: project benchcopy and its big table' bash -c "bash '$steps/project.sh' benchcopy && bash '$steps/big-table.sh' benchcopy $rows"
  step 'cut 3: the VM killed during the copy into the member' in_project benchcopy '
    bench_test machine_bench_enters_the_container_mode >"$FMB_ROOT/copy-enter.log" 2>&1 &
    gesture=$!
    seen=
    for _ in $(seq 1 1200); do
      if mariadb_native -N -e "SHOW FULL PROCESSLIST" | grep -q "big_rows"; then seen=1; break; fi
      kill -0 $gesture 2>/dev/null || break
      sleep 0.5
    done
    [ -n "$seen" ] && echo "the copy reads big_rows" || echo "the copy was never seen reading big_rows"
    tokens
    bash "$FMB_REPO/scripts/testing/machine-bench/kill-vm.sh"
    for _ in $(seq 1 600); do kill -0 $gesture 2>/dev/null || break; sleep 1; done
    kill -0 $gesture 2>/dev/null && { echo "the gesture still runs 600 s after the kill"; kill $gesture; }
    cat "$FMB_ROOT/copy-enter.log"
    tokens'
  # Issue #363: the launch replays the copy the killed VM interrupted.
  step 'cut 3: the next launch and the token' in_project benchcopy 'FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_replays_the_launch_pass; app_quits; tokens; read_from_pod'
  step 'cut 3: the pod switched on again' in_project benchcopy 'FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_enters_the_container_mode; tokens; read_from_pod'
  step 'benchmaria back to native, data read natively' in_bench '
    FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_returns_to_native
    echo "-- native tables"; mariadb_native benchmaria -e "SHOW TABLES; SELECT id, label FROM bench_rows" 2>&1 || true'
else
  step 'the installed client takes over a running Machine' in_bench '
    printf "[engine]\nhelper_binaries_dir = [\"/opt/podman/bin\"]\n" >"$XDG_CONFIG_HOME/containers/containers.conf"
    export PATH=$(echo "$PATH" | tr ":" "\n" | grep -vx "$FMB_PODMAN_BIN" | paste -sd: -)
    command -v podman; podman version
    echo "-- machine list"; podman machine list
    echo "-- machine list --all-providers"; podman machine list --all-providers || true
    bench_test machine_bench_detects_the_engine
    bench_test machine_bench_reads_the_status
    read_from_pod'
  printf '[engine]\nhelper_binaries_dir = ["/opt/podman/bin"]\n' >"$FMB_ROOT/config/containers/containers.conf"
  unset FMB_PODMAN_BIN
  step 'the next launch under the installed client' in_bench 'bench_test machine_bench_replays_the_launch_pass; app_quits; pod_reads; read_from_pod'
  step 'switch off and on under the installed client' in_bench 'FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_switches_the_pod_off; FADOGEN_MACHINE_BENCH_EXPECT=ok bench_test machine_bench_enters_the_container_mode; write_right_after newclient; read_from_pod'
  step 'the Machine stopped, then booted by the installed client' in_bench 'podman machine stop 2>&1 | tail -1; bench_test machine_bench_replays_the_launch_pass; app_quits; pod_reads; read_from_pod; podman version; podman info --format "{{.Host.CgroupManager}}"; podman network inspect fadogen --format "{{.Options}}"'
  step 'the Machine recreated by the installed client' in_bench 'podman machine rm -f podman-machine-default 2>&1 | tail -1; bench_test machine_bench_reads_the_status; bench_test machine_bench_replays_the_launch_pass; app_quits; tokens'
  step 'the gesture that brings the Machine back' in_bench 'bench_test machine_bench_enters_the_container_mode; pod_reads; tokens; read_from_pod; podman version; podman info --format "{{.Host.CgroupManager}}"'
  step 'back to native from the recreated Machine' in_bench '
    echo "-- native tables before"; mariadb_native benchmaria -e "SHOW TABLES; SELECT id, label FROM bench_rows" 2>&1 || true
    echo "-- member tables before"; podman exec fadogen-benchmaria-db sh -c "mariadb -uroot -p\"\$MARIADB_ROOT_PASSWORD\" benchmaria -e \"SHOW TABLES\"" 2>&1 | head -20 || true
    bench_test machine_bench_returns_to_native
    echo "-- native tables"; mariadb_native benchmaria -e "SHOW TABLES; SELECT id, label FROM bench_rows" 2>&1 || true'
fi
echo "Logs: $logs"
