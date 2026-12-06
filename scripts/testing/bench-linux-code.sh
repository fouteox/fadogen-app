#!/bin/bash
# The strings passed to vm and step run in the VM shell: expanding them there is the point.
# shellcheck disable=SC2016,SC2029,SC2088
# Runs Fadogen's own Container mode code on a disposable Tart VM (issue #192).
#
# Usage: bench-linux-code.sh <debian|fedora|ubuntu|ubuntu-desktop> <new log directory>
#
# Clones a VM that did not exist, never selects one that does, and deletes it
# on the way out. Builds no Tauri app: the crate's ignored bench tests run
# under `cargo test --lib`, as the Linux job of the CI compiles them. See
# docs/testing/container-mode-linux-code-bench.md.
#
# Cirrus Labs publishes no Ubuntu 26.04 image: ubuntu and ubuntu-desktop clone
# the local base VMs that scripts/testing/build-ubuntu-tart-image.sh builds
# from the official ISOs, and follow the APT path of Debian.
set -euo pipefail

distro=$1
logs=$2
repo=$(cd "$(dirname "$0")/../.." && pwd)
vm_scripts=$repo/scripts/testing/linux-code-bench
case $distro in
  debian) image=ghcr.io/cirruslabs/debian:trixie ;;
  fedora) image=ghcr.io/cirruslabs/fedora:42 ;;
  ubuntu) variant=server ;;
  ubuntu-desktop) variant=desktop ;;
  *) echo "unknown distribution: $distro" >&2; exit 2 ;;
esac
if [ -n "${variant:-}" ]; then
  image=fadogen-ubuntu2604-$variant-base
  tart list --quiet | grep -qx "$image" || {
    echo "base VM $image missing: scripts/testing/build-ubuntu-tart-image.sh $variant $image" >&2
    exit 2
  }
fi
mkdir "$logs"
name=fadogen-bench192-$distro-$(uuidgen | tr '[:upper:]' '[:lower:]' | cut -c1-6)
keys=$(mktemp -d)
cleanup() {
  # A bench that fails is measured by hand before its VM goes: the VM is held
  # for as long as the file FADOGEN_LINUX_BENCH_HOLD names exists.
  if [ -n "${FADOGEN_LINUX_BENCH_HOLD:-}" ] && [ -e "$FADOGEN_LINUX_BENCH_HOLD" ]; then
    echo "Holding $name: ssh ${options[*]:-} admin@${ip:-}"
    while [ -e "$FADOGEN_LINUX_BENCH_HOLD" ]; do sleep 5; done
  fi
  tart stop "$name" >/dev/null 2>&1 || true
  tart delete "$name" >/dev/null 2>&1 || true
  rm -rf "$keys"
  echo "Deleted disposable VM: $name"
}
trap cleanup EXIT

echo "Cloning disposable VM: $name"
tart clone "$image" "$name"
# rustc is killed at 6 GiB when the whole suite of the crate compiles.
tart set "$name" --cpu 4 --memory 12288 --disk-size 40
tart run --no-graphics "$name" >"$logs/tart-run.log" 2>&1 &
until tart exec "$name" true 2>/dev/null; do sleep 2; done
ip=$(tart ip --wait 120 "$name")
# The shell of an app denied the macOS local network permission reaches no VM.
ping -c 2 -t 3 "$ip" >/dev/null && nc -z -G 3 "$ip" 22

ssh-keygen -q -t ed25519 -N '' -f "$keys/key"
# The guest agent supplies the host identity before any SSH connection.
tart exec -i "$name" sudo bash -s -- "$(cat "$keys/key.pub")" >"$keys/hostkey" <<'BOOTSTRAP'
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
# vmnet's DNS forwarder answers SERVFAIL to names without IPv6 records.
mkdir -p /etc/systemd/resolved.conf.d
printf '[Resolve]\nDNS=1.1.1.1\nDomains=~.\n' >/etc/systemd/resolved.conf.d/bench.conf
systemctl restart systemd-resolved
# The image gives admin a well-known password.
usermod -p '*' admin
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
echo "$ip $(tail -1 "$keys/hostkey")" >"$keys/known_hosts"
options=(-F /dev/null -o BatchMode=yes -o StrictHostKeyChecking=yes -o "UserKnownHostsFile=$keys/known_hosts" -i "$keys/key")
vm() { ssh "${options[@]}" "admin@$ip" "$@" </dev/null; }
step() { echo "== $1"; shift; vm "$@" 2>&1 | tee -a "$logs/bench.log"; }

# zsh is what the shell integration tests run, as the Linux job of the CI installs it.
if [ "$distro" != fedora ]; then
  vm 'export DEBIAN_FRONTEND=noninteractive; sudo apt-get update -qq && sudo apt-get install -y -qq build-essential pkg-config libssl-dev curl git rsync jq libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libcap2-bin xdg-utils podman uidmap passt dbus-user-session zsh' >"$logs/packages.log" 2>&1
else
  # libxcrypt-compat is what the published native PHP needs on Fedora (issue #208).
  vm 'sudo dnf -y -q upgrade podman netavark aardvark-dns passt crun conmon container-selinux && sudo dnf -y -q install gcc gcc-c++ make pkgconf-pkg-config openssl-devel webkit2gtk4.1-devel libappindicator-gtk3-devel librsvg2-devel patchelf rsync jq git audit libcap sqlite libxcrypt-compat zsh' >"$logs/packages.log" 2>&1
fi
vm 'curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal' >>"$logs/packages.log" 2>&1
# The user manager started with the first SSH session, before dbus-user-session
# was installed, and back-to-back steps never let it stop: without its bus Podman
# cannot move an exec into a delegated scope, and crun is refused cgroup.procs.
vm 'systemctl --user daemon-reload && systemctl --user start dbus.socket && test -S "$XDG_RUNTIME_DIR/bus"'

rsync -a -e "ssh ${options[*]}" --exclude .git --exclude node_modules --exclude src-tauri/target \
  --exclude src-tauri/resources --exclude src-tauri/.fixtures --exclude dist "$repo/" "admin@$ip:fadogen/"
scp -q "${options[@]}" "$vm_scripts"/* "admin@$ip:"
# tauri-build only looks at the names of the bundled resources, as in the CI.
vm 'mkdir -p ~/fadogen/src-tauri/resources/licenses ~/Sites ~/fadogen-bench && cd ~/fadogen/src-tauri/resources && touch php-ci.placeholder caddy cloudflared cacert.pem mailpit composer.phar fadogen-shim'

php_image=docker.io/serversideup/php:8.4.23-frankenphp-v4.5.1
tests=commands::services::mode::linux_bench_tests
step 'Laravel tree' "cd ~/Sites && podman run --rm --user 0:0 --security-opt label=disable -v \$HOME/Sites:\$HOME/Sites -w \$HOME/Sites $php_image composer create-project --no-interaction --quiet laravel/laravel benchmaria 2>&1 | tail -1; bash ~/project-setup.sh benchmaria mariadb 3306 6379"
step 'the whole suite of the crate' '. ~/bench-env.sh; cd ~/fadogen/src-tauri && cargo test --locked --lib >/tmp/suite.log 2>&1; grep "^test result\|^    [a-z_]*::\|panicked at" /tmp/suite.log; grep -A12 "^---- " /tmp/suite.log | cut -c1-400'
step 'the Engine is detected available' ". ~/bench-env.sh; bench_test $tests::linux_bench_detects_an_available_engine | grep 'bench\]\|test result'"
step 'native services' 'bash ~/hold-natives.sh mariadb:12:3306,redis:8:6379,mysql:9:3307,valkey:9:6380,postgresql:18:5432'
step 'MariaDB 12 and Redis 8' '~/fadogen-bench/app/bin/mariadb/12/bin/mariadb -h127.0.0.1 -uroot -e "CREATE DATABASE IF NOT EXISTS benchmaria"; bash ~/round-trip.sh benchmaria'
step 'MySQL 9 and Valkey 9' 'bash ~/new-project.sh benchmysql mysql 3307 6380 && bash ~/round-trip.sh benchmysql'
step 'PostgreSQL 18 and Redis 8' 'bash ~/new-project.sh benchpg pgsql 5432 6379 && bash ~/round-trip.sh benchpg'
step 'pod left on for the reads' ". ~/bench-env.sh; pkill -o php-fpm; bench_test $tests::linux_bench_enters_the_container_mode | grep 'bench\] enter'; bench_test $tests::linux_bench_probes_the_project_write | grep 'bench\] probe'; bash ~/observe.sh benchmaria"
step 'shared services and proxy' 'bash ~/shared.sh benchmaria && bash ~/proxy.sh benchmaria'
step 'exec window of issue #204' 'bash ~/exec-gap.sh benchmaria'

before=$(tart exec "$name" cat /proc/sys/kernel/random/boot_id)
# The guest agent dies with the guest, so the call is left behind rather than waited on.
tart exec "$name" sudo systemctl reboot >/dev/null 2>&1 &
reboot=$!
sleep 10
kill "$reboot" 2>/dev/null || true
until after=$(tart exec "$name" cat /proc/sys/kernel/random/boot_id 2>/dev/null) && [ -n "$after" ] && [ "$after" != "$before" ]; do sleep 2; done
sleep 15
{
  echo "boot_id before: $before"
  echo "boot_id after:  $after"
  # Read through the guest agent, which is no logind session.
  tart exec "$name" bash -c 'loginctl show-user admin -p State -p Linger; sudo -u admin XDG_RUNTIME_DIR=/run/user/1000 systemctl --user show "fadogen-*-pod.service" -p Id -p ActiveState -p ActiveEnterTimestamp'
} | tee -a "$logs/bench.log"
ip=$(tart ip --wait 120 "$name")
sed -i '' "s/^[0-9.]* /$ip /" "$keys/known_hosts"
step 'launch pass after the reboot' ". ~/bench-env.sh; cp ~/fadogen-bench/shared/caddy ~/fadogen-bench/app/bin/caddy; sudo setcap cap_net_bind_service=+ep ~/fadogen-bench/app/bin/caddy; bench_test $tests::linux_bench_replays_the_launch_pass | grep 'bench\] \(launch\|log\|linger\|network\)\|test result'; systemctl --user show fadogen-benchmaria-pod.service -p ActiveEnterTimestamp"
# Issue #367: the Caddy of the pass above outlived its test process, as it
# outlives an app killed without its shutdown, and the next pass stops it.
step 'launch pass again, without a reboot' ". ~/bench-env.sh; bench_test $tests::linux_bench_replays_the_launch_pass | grep 'bench\] \(launch\|log\)\|test result'; echo \"caddy processes: \$(pgrep -c -x caddy)\""
step 'admin API of the Proxy local out of reach of the pod' ". ~/bench-env.sh; bench_test $tests::linux_bench_keeps_the_admin_api_from_the_pod | grep 'bench\] \(admin\|reload\|log\)\|test result'"
step 'admin socket of the pinned Caddy' ". ~/bench-env.sh; cd ~/fadogen/src-tauri && FADOGEN_CADDY_BINARY=\$HOME/fadogen-bench/shared/caddy cargo test --locked --lib admin_socket_tests -- --ignored --test-threads=1 2>&1 | grep '^test '"
if [ "${distro%-desktop}" = ubuntu ]; then
  # The journal is persistent on Ubuntu, and the kernel transport read without
  # -k, which implies -b, covers both boots of the bench, by profile.
  step 'AppArmor denials' 'sudo journalctl _TRANSPORT=kernel --no-pager | grep "apparmor=\"DENIED\"" | grep -o "profile=\"[^\"]*\"" | sort | uniq -c; echo "AppArmor DENIED, every boot: $(sudo journalctl _TRANSPORT=kernel --no-pager | grep -c "apparmor=\"DENIED\"")"'
fi
if [ "$distro" = fedora ]; then
  # ausearch reads standard input when it is no terminal.
  step 'AVC denials' 'echo "AVC today: $(sudo ausearch -m avc -ts today </dev/null 2>/dev/null | grep -c "^type=AVC")"'
fi
echo "Logs: $logs"
