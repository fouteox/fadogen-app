# Sourced by every step of the Machine bench. Isolates Podman under the
# bench root, so no Machine of the user is ever listed, started or written to,
# and names what the crate's bench tests read.
#
# Requires FMB_ROOT, FMB_TMP and FMB_REPO; FMB_PODMAN_BIN puts another Podman
# client first on the PATH, FMB_PROVIDER picks the provider of a new Machine.
: "${FMB_ROOT:?}" "${FMB_TMP:?}" "${FMB_REPO:?}"
export XDG_CONFIG_HOME=$FMB_ROOT/config
export XDG_DATA_HOME=$FMB_ROOT/data
# The API and gvproxy sockets live under the temporary directory on macOS,
# whose path must stay short enough for a Unix socket.
export TMPDIR=$FMB_TMP
if [ -n "${FMB_PODMAN_BIN:-}" ]; then
  export PATH=$FMB_PODMAN_BIN:$PATH
fi
if [ -n "${FMB_PROVIDER:-}" ]; then
  export CONTAINERS_MACHINE_PROVIDER=$FMB_PROVIDER
fi
export CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0
export FADOGEN_DISPOSABLE_MACHINE_BENCH=1
export FADOGEN_MACHINE_BENCH_DATA=$FMB_ROOT/app
export FADOGEN_MACHINE_BENCH_NAME=${BENCH_NAME:-benchmaria}
export FADOGEN_MACHINE_BENCH_PROJECT=$FMB_ROOT/Sites/$FADOGEN_MACHINE_BENCH_NAME
export FADOGEN_MACHINE_BENCH_RELEASE=$FMB_ROOT/release
FMB_PHP_IMAGE=docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1
FMB_SHARED=/Users/Shared/Fadogen

# One test of the crate, its own lines only.
bench_test() {
  (cd "$FMB_REPO/src-tauri" && cargo test --locked --lib \
    "commands::services::mode::machine_bench_tests::$1" -- --ignored --nocapture --exact 2>&1) |
    grep '\[bench\]\|test result\|panicked' | cut -c1-1200
}

# The process of the VM this bench created, whichever provider runs it. The
# program is the first word: gvproxy names vfkit in its own arguments.
vm_pid() { pgrep -f "^[^ ]*/(krunkit|vfkit) .*$FMB_ROOT" | head -1; }

# The gvproxy of the bench VM, which carries its ssh port and the pods'
# published ports.
gvproxy_pid() { pgrep -f "^[^ ]*/gvproxy .*$FMB_TMP" | head -1; }

# The pod of the project, as Podman inside the Machine sees it.
pod_reads() {
  local p=fadogen-$FADOGEN_MACHINE_BENCH_NAME
  echo "-- machine list"; podman machine list --all-providers 2>/dev/null || podman machine list
  echo "-- units"; podman machine ssh -- systemctl --user list-units --all --no-legend "$p-*" 2>&1 | cut -c1-160 || true
  echo "-- containers"; podman ps -a --format '{{.Names}} {{.Status}}' 2>&1 | grep "$p" || true
  echo "-- volumes"; podman volume ls --format '{{.Name}}' 2>&1 | grep "$p" || true
  echo "-- quadlet files"; podman machine ssh -- ls .config/containers/systemd 2>&1 || true
  echo "-- pods"; podman pod ps --format '{{.Name}} {{.Status}} {{.InfraID}}' 2>&1 || true
  echo "-- journal of the pod service, across boots"
  podman machine ssh -- journalctl --user --no-pager -n 40 -u "$p-pod.service" 2>&1 | cut -c1-300 || true
}

# The published port of the PHP member, from the reference copy of the pod.
# The helpers below never fail: the steps run under `set -e`, and a read
# that finds nothing is a measure, not a broken bench.
pod_port() {
  { grep -ho '127.0.0.1:[0-9]*:8080' "$FADOGEN_MACHINE_BENCH_DATA/units/fadogen-$FADOGEN_MACHINE_BENCH_NAME.pod" 2>/dev/null || true; } | head -1 | cut -d: -f2
}

# The project read through its own framework, from the pod.
read_from_pod() {
  local port answer; port=$(pod_port)
  # A member just started may not answer yet: up to 30 s before giving up.
  for _ in $(seq 1 15); do
    answer=$(curl -s -m 15 "http://127.0.0.1:$port/bench/read" | grep '^{' | cut -c1-400 || true)
    [ -n "$answer" ] && { echo "$answer"; return 0; }
    sleep 2
  done
  echo "no JSON answer on port $port after 30 s"
}

# One write through the framework, sent the moment the gesture before it
# returned, with no wait: what a developer's first request does. The answer
# is printed whatever it is.
write_right_after() {
  echo "write $1: $(curl -s -m 15 "http://127.0.0.1:$(pod_port)/bench/write/$1" | head -c 300 || true)"
}

# What the app does to its Proxy local when it quits: each launch pass runs
# in a process of its own, and the next one must find the ports free.
app_quits() { pkill -f "$FMB_ROOT/app/bin/caddy" || true; sleep 1; }

# Artisan of the project against the NATIVE services, from a throwaway
# container of the bench Machine, which reaches the host loopback through
# the gateway gvproxy answers on.
artisan_native() {
  local p=$FADOGEN_MACHINE_BENCH_PROJECT
  podman run --rm --user 0:0 -e DB_HOST=host.containers.internal -e REDIS_HOST=host.containers.internal \
    -v "$p:$p" -w "$p" "$FMB_PHP_IMAGE" php artisan "$@" 2>&1 | grep -v 'NOTICE (generate-ssl)'
}

mariadb_native() { "$FMB_SHARED/mariadb/12/bin/mariadb" -h127.0.0.1 -P3306 -uroot "$@"; }

# The copy-due and member-owed tokens, and the backups of the copies.
tokens() {
  echo "-- tokens"; find "$FADOGEN_MACHINE_BENCH_DATA" \( -name '*.copy-due' -o -name '*.member-owed' \) -print 2>/dev/null | sed "s|$FMB_ROOT/||" || true
  echo "-- backups"; ls -la "$FADOGEN_MACHINE_BENCH_DATA/data-backups" 2>/dev/null | tail -n +2 || true
}
