#!/bin/bash
# The strings passed to vm and step run in the VM shell: expanding them there is the point.
# shellcheck disable=SC2016,SC2029,SC2088
# Runs Fadogen's own Container mode code on a disposable Incus VM (issue #192),
# which scripts/testing/disposable_vm.py creates.
#
# Usage: bench-linux-code.sh <debian|fedora|ubuntu|ubuntu-desktop> <new log directory>
#
# Creates a VM that did not exist, never selects one that does, and deletes it
# on the way out. Builds no Tauri app: the crate's ignored bench tests run
# under `cargo test --lib`, as the Linux job of the CI compiles them. See
# docs/testing/container-mode-linux-code-bench.md. ubuntu and ubuntu-desktop
# follow the APT path of Debian.
set -euo pipefail

distro=$1
logs=$2
repo=$(cd "$(dirname "$0")/../.." && pwd)
vm_scripts=$repo/scripts/testing/linux-code-bench
vms() { python3 "$repo/scripts/testing/disposable_vm.py" "$@"; }
case $distro in
  debian | fedora | ubuntu | ubuntu-desktop) ;;
  *) echo "unknown distribution: $distro" >&2; exit 2 ;;
esac
mkdir "$logs"
name=fadogen-bench192-$distro-$(od -An -N3 -tx1 /dev/urandom | tr -d " \n")
keys=$(mktemp -d)
created=false
cleanup() {
  # A bench that fails is measured by hand before its VM goes: the VM is held
  # for as long as the file FADOGEN_LINUX_BENCH_HOLD names exists.
  if [ -n "${FADOGEN_LINUX_BENCH_HOLD:-}" ] && [ -e "$FADOGEN_LINUX_BENCH_HOLD" ]; then
    echo "Holding $name: ssh ${options[*]:-} admin@${ip:-}"
    while [ -e "$FADOGEN_LINUX_BENCH_HOLD" ]; do sleep 5; done
  fi
  rm -rf "$keys"
  # A name that was already taken belongs to another VM, never deleted here.
  if [ "$created" = false ]; then return; fi
  if ! vms delete "$name"; then
    echo "Could not delete the disposable VM: $name" >&2
    exit 1
  fi
  echo "Deleted disposable VM: $name"
}
trap cleanup EXIT

# The sha256 digests GitHub publishes for the Mailpit assets, read here and
# handed to the VM as a checksums file, before any VM exists. The API answers
# an anonymous runner with 403 once the hourly limit its shared address draws
# on is spent, and the token the workflow passes draws on a limit of its own,
# as in scripts/setup-binaries.ts. No token enters the VM.
mailpit_ver=$(jq -er .mailpit "$repo/bundled-versions.json")
auth=()
if [ -n "${GITHUB_TOKEN:-}" ]; then auth=(-H "Authorization: Bearer $GITHUB_TOKEN"); fi
if ! curl -fsSL --retry 5 --retry-all-errors --retry-delay 5 --connect-timeout 30 "${auth[@]}" \
  "https://api.github.com/repos/axllent/mailpit/releases/tags/$mailpit_ver" \
  | jq -er '.assets[] | select(.digest) | "\(.digest | ltrimstr("sha256:"))  \(.name)"' \
    >"$keys/mailpit-checksums.txt"; then
  echo "Could not read the published digests of Mailpit $mailpit_ver" >&2
  exit 1
fi

if vms exists "$name"; then
  echo "A VM named $name already exists" >&2
  exit 1
fi
created=true
echo "Creating disposable VM: $name"
# rustc is killed at 6 GiB when the whole suite of the crate compiles.
vms create "$distro" "$name" --cpu 4 --memory 12288 --disk 40 --log "$logs/vm-create.log"
ip=$(vms ip "$name")

ssh-keygen -q -t ed25519 -N '' -f "$keys/key"
# The guest agent supplies the host identity before any SSH connection.
vms exec --input "$name" -- sudo bash -s -- "$(cat "$keys/key.pub")" >"$keys/hostkey" <<'BOOTSTRAP'
set -eu
if command -v apt-get >/dev/null; then
  # The image schedules unattended upgrades, which would hold the APT lock mid-run.
  systemctl disable --now apt-daily.timer apt-daily-upgrade.timer
  systemd-run --wait --quiet --property=After=apt-daily.service --property=After=apt-daily-upgrade.service true
  # Ubuntu also runs unattended-upgrades as a service of its own.
  if systemctl cat unattended-upgrades.service >/dev/null 2>&1; then
    systemctl disable --now unattended-upgrades.service
  fi
fi
install -d -m 700 -o admin -g admin /home/admin/.ssh
printf '%s\n' "$1" >/home/admin/.ssh/authorized_keys
chown admin:admin /home/admin/.ssh/authorized_keys
chmod 600 /home/admin/.ssh/authorized_keys
if command -v restorecon >/dev/null; then restorecon -R /home/admin/.ssh; fi
# What the bench tests require before they touch the host.
touch /etc/fadogen-bench-vm
mkdir -p /srv/fadogen-bench-foreign
cat /etc/ssh/ssh_host_ed25519_key.pub
BOOTSTRAP
hostkey=$(tail -1 "$keys/hostkey")
echo "$ip $hostkey" >"$keys/known_hosts"
options=(-F /dev/null -o BatchMode=yes -o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$keys/known_hosts" -i "$keys/key")
vm() { ssh "${options[@]}" "admin@$ip" "$@" </dev/null; }
step() { echo "== $1"; shift; vm "$@" 2>&1 | tee -a "$logs/bench.log"; }

# zsh is what the shell integration tests run, as the Linux job of the CI installs it.
# An archive can publish between the read of its index and the download, its
# pool then answering 404 for a build the index still names, issue #499: the
# whole command is retried, the next index naming what the pool serves.
install_packages() {
  local attempt
  for attempt in 1 2 3; do
    if vm "$1" >>"$logs/packages.log" 2>&1; then return 0; fi
    if [ "$attempt" -eq 3 ]; then return 1; fi
    echo "package attempt $attempt failed, retrying" >>"$logs/packages.log"
    sleep 30
  done
}
: >"$logs/packages.log"
if [ "$distro" != fedora ]; then
  install_packages 'export DEBIAN_FRONTEND=noninteractive; sudo apt-get update -qq && sudo apt-get install -y -qq build-essential pkg-config libssl-dev curl git rsync jq libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libcap2-bin xdg-utils podman uidmap passt dbus-user-session zsh procps libnss3-tools'
else
  install_packages 'sudo dnf -y -q --refresh install podman netavark aardvark-dns passt crun conmon container-selinux gcc gcc-c++ make pkgconf-pkg-config openssl-devel webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel patchelf rsync jq git audit libcap sqlite zsh tar procps-ng nss-tools && sudo dnf -y -q upgrade podman netavark aardvark-dns passt crun conmon container-selinux'
fi
vm 'curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal' >>"$logs/packages.log" 2>&1
# The user manager started with the first SSH session, before dbus-user-session
# was installed, and back-to-back steps never let it stop: without its bus Podman
# cannot move an exec into a delegated scope, and crun is refused cgroup.procs.
vm 'systemctl --user daemon-reload && systemctl --user start dbus.socket && test -S "$XDG_RUNTIME_DIR/bus"'

rsync -a -e "ssh ${options[*]}" --exclude .git --exclude node_modules --exclude src-tauri/target \
  --exclude src-tauri/resources --exclude src-tauri/.fixtures --exclude dist "$repo/" "admin@$ip:fadogen/"
scp -q "${options[@]}" "$vm_scripts"/* "$keys/mailpit-checksums.txt" "admin@$ip:"
# tauri-build only looks at the names of the bundled resources, so the
# stand-ins of scripts/prerequisites.sh do, as in the CI.
vm 'mkdir -p ~/Sites ~/fadogen-bench && bash ~/fadogen/scripts/prerequisites.sh resources'

php_image=docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4
tests=commands::services::mode::linux_bench_tests
echo "== Laravel tree"
# Later steps read this tree: without it the bench stops here, on Composer's
# own error. laravel-tree.log keeps every attempt. A retry that passed still
# shows in the job log, as a warning followed by the end of each failed attempt.
if ! vm "bash ~/laravel-tree.sh $php_image benchmaria" >"$logs/laravel-tree.log" 2>&1; then
  tail -n 30 "$logs/laravel-tree.log" | tee -a "$logs/bench.log"
  echo "Could not create the Laravel tree: see $logs/laravel-tree.log" >&2
  exit 1
fi
failed='^== composer create-project, attempt [0-9] failed'
if grep -q "$failed" "$logs/laravel-tree.log"; then
  echo "::warning::composer create-project passed only after a retry, failed attempts: $(grep -c "$failed" "$logs/laravel-tree.log"), see laravel-tree.log"
  grep -B 15 "$failed" "$logs/laravel-tree.log" | tee -a "$logs/bench.log"
fi
vm 'bash ~/project-setup.sh benchmaria mariadb 3306 6379' 2>&1 | tee -a "$logs/bench.log"
step 'the whole suite of the crate' '. ~/bench-env.sh; cd ~/fadogen/src-tauri && { cargo test --locked --lib >/tmp/suite.log 2>&1 || bench_failed "the whole suite of the crate"; }; grep "^test result\|^    [a-z_]*::\|panicked at" /tmp/suite.log; grep -A12 "^---- " /tmp/suite.log | cut -c1-400'
step 'the Engine is detected available' ". ~/bench-env.sh; bench_test $tests::linux_bench_detects_an_available_engine | grep 'bench\]\|test result'"
step 'native services' 'bash ~/hold-natives.sh mariadb:12:3306,redis:8:6379,mysql:9:3307,valkey:9:6380,postgresql:18:5432'
step 'MariaDB 12 and Redis 8' '~/fadogen-bench/app/bin/mariadb/12/bin/mariadb -h127.0.0.1 -uroot -e "CREATE DATABASE IF NOT EXISTS benchmaria"; bash ~/round-trip.sh benchmaria'
step 'MySQL 9 and Valkey 9' 'bash ~/new-project.sh benchmysql mysql 3307 6380 && bash ~/round-trip.sh benchmysql'
step 'PostgreSQL 18 and Redis 8' 'bash ~/new-project.sh benchpg pgsql 5432 6379 && bash ~/round-trip.sh benchpg'
# The newest PHP line makes the whole round trip, its native return on the
# native 8.6 the held services installed.
step 'PHP 8.6' 'bash ~/new-project.sh bench86 pgsql 5432 6379 && BENCH_DROP_NATIVE_PHP=1 bash ~/round-trip.sh bench86 8.6'
# Issue #77 and the Octane path of ADR 0018 on the image the catalogue pins:
# a tree whose path holds a space, served classically, then by Octane.
step 'a tree with a space, classic and Octane' 'bash ~/spaced.sh benchspaced "bench spaced" && bash ~/spaced.sh benchoctane "bench octane" octane'
# The compiled starters, which no PHP serves, with a database and a cache.
step 'Laravel Go' 'bash ~/compiled.sh go benchgo'
step 'Laravel Rust' 'bash ~/compiled.sh rust benchrust'
step 'pod left on for the reads' ". ~/bench-env.sh; pkill -o php-fpm; bench_test $tests::linux_bench_enters_the_container_mode | grep 'bench\] enter'; bench_test $tests::linux_bench_probes_the_project_write | grep 'bench\] probe'; bash ~/observe.sh benchmaria"
step 'shared services and proxy' 'bash ~/shared.sh benchmaria && bash ~/proxy.sh benchmaria'
step 'exec window of issue #204' 'bash ~/exec-gap.sh benchmaria'
# ADR 0028: the Octane project of the spaced step, back in the Native mode,
# served by its own FrankenPHP and read through the Caddy shared.sh pinned.
step 'native Octane' 'bash ~/native-octane.sh benchoctane "bench octane"'

{
  vms reboot "$name"
  sleep 15
  # Read through the guest agent, which is no logind session.
  vms exec "$name" -- bash -c 'loginctl show-user admin -p State -p Linger; sudo -u admin XDG_RUNTIME_DIR=/run/user/$(id -u admin) systemctl --user show "fadogen-*-pod.service" -p Id -p ActiveState -p ActiveEnterTimestamp'
} | tee -a "$logs/bench.log"
ip=$(vms ip "$name")
# The guest agent supplies the host identity again: the ubuntu-desktop guest
# now and then presents new host keys after the reboot, issue #458. The run
# then carries a warning, and hostkey-change.log keeps the times of the key
# files, what cloud-init made of the instance and the journals of both boots.
rebooted=$(vms exec "$name" -- cat /etc/ssh/ssh_host_ed25519_key.pub) || rebooted=unreadable
if [ "$rebooted" != "$hostkey" ]; then
  echo "::warning::SSH host key of $name changed across the reboot, issue #458: see hostkey-change.log"
  vms exec "$name" -- sudo bash -c 'ls -l --time-style=full-iso /etc/ssh/ssh_host_*; cloud-init status --long; head -n 1 /var/lib/cloud/data/instance-id /var/lib/cloud/data/previous-instance-id; grep -i "instance\|datasource\|ssh" /var/log/cloud-init.log; echo "== previous boot"; journalctl -b -1 -o short-iso --no-pager; echo "== this boot"; journalctl -b -o short-iso --no-pager' >"$logs/hostkey-change.log" 2>&1 || true
  {
    echo "== SSH host key changed across the reboot"
    grep -m 12 "ssh_host_\|instance-id\|previous-instance-id\|^status:" "$logs/hostkey-change.log" || true
  } | tee -a "$logs/bench.log"
  if [ "$rebooted" = unreadable ]; then
    echo "Could not read the host key of $name after the reboot" >&2
    exit 1
  fi
  hostkey=$rebooted
fi
echo "$ip $hostkey" >"$keys/known_hosts"
step 'launch pass after the reboot' ". ~/bench-env.sh; cp ~/fadogen-bench/shared/caddy ~/fadogen-bench/app/bin/caddy; sudo setcap cap_net_bind_service=+ep ~/fadogen-bench/app/bin/caddy; bench_test $tests::linux_bench_replays_the_launch_pass | grep 'bench\] \(launch\|log\|linger\|network\)\|test result'; systemctl --user show fadogen-benchmaria-pod.service -p ActiveEnterTimestamp"
# Issue #367: the Caddy of the pass above outlived its test process, as it
# outlives an app killed without its shutdown, and the next pass stops it.
step 'launch pass again, without a reboot' ". ~/bench-env.sh; bench_test $tests::linux_bench_replays_the_launch_pass | grep 'bench\] \(launch\|log\)\|test result'; echo \"caddy processes: \$(pgrep -c -x caddy)\""
step 'admin API of the Proxy local out of reach of the pod' ". ~/bench-env.sh; bench_test $tests::linux_bench_keeps_the_admin_api_from_the_pod | grep 'bench\] \(admin\|reload\|log\)\|test result'"
step 'admin socket of the pinned Caddy' ". ~/bench-env.sh; cd ~/fadogen/src-tauri && { FADOGEN_CADDY_BINARY=\$HOME/fadogen-bench/shared/caddy cargo test --locked --lib admin_socket_tests -- --ignored --test-threads=1 2>&1 || bench_failed admin_socket_tests; } | grep '^test '"
if [ "${distro%-desktop}" = ubuntu ]; then
  step 'AppArmor denials' 'bash ~/apparmor-denials.sh'
fi
if [ "$distro" = fedora ]; then
  # ausearch reads standard input when it is no terminal.
  step 'AVC denials' 'echo "AVC today: $(sudo ausearch -m avc -ts today </dev/null 2>/dev/null | grep -c "^type=AVC")"'
fi
echo "Logs: $logs"
# The steps print what they measure and go on, so a failed test anywhere fails
# the driver here, which is the verdict the VM benches workflow reports.
failed=$(vm 'cat ~/fadogen-bench/failed-tests 2>/dev/null || true')
if [ -n "$failed" ] || grep -q '^test result: FAILED\|panicked at' "$logs/bench.log"; then
  if [ -n "$failed" ]; then printf '%s\n' "$failed" | sed 's/^/Failed: /' >&2; fi
  echo "A test failed: see $logs/bench.log" >&2
  exit 1
fi
