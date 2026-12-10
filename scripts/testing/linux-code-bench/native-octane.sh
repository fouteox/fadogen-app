#!/bin/bash
# Usage: native-octane.sh <name> <directory>
# The Octane project of spaced.sh, back in the Native mode, where its own
# FrankenPHP serves it, ADR 0028. A launch of the app starts the server and
# the watcher of ADR 0018, which a test holds until this script releases
# them. The bench reads the project through the file the Proxy local
# imports, counts the requests one worker served, edits a route the watcher
# must reload, and reads both ports on the loopback only. Octane off then
# hands the project to its PHP-FPM, and Octane on again followed by an entry
# into the Container mode and the way back leave one server at a time.
set -u
name=$1; dir=$2
export BENCH_NAME=$name BENCH_DIR=$dir BENCH_OCTANE=1
. ~/bench-env.sh
T=commands::services::mode::linux_bench_tests
tree=$HOME/Sites/$dir
holder=~/fadogen-bench/octane-holder.log
release=~/fadogen-bench/octane-release
say() { printf '\n== %s\n' "$*"; }

# The Caddy shared.sh pinned, on high ports, importing the project files the
# app wrote. It reads them at its start, so a gesture that rewrites one
# restarts it.
cd ~/fadogen-bench/shared
printf '{\n  http_port 8081\n  https_port 8443\n  admin off\n  skip_install_trust\n}\nimport %s/fadogen-bench/app/config/caddy/projects/*\n' "$HOME" >Caddyfile.octane
proxy_start() {
  (cd ~/fadogen-bench/shared && nohup ./caddy run --config Caddyfile.octane --adapter caddyfile >caddy-octane.log 2>&1 </dev/null &)
  sleep 3
}
proxy_stop() { pkill -x caddy; sleep 1; }

# A JSON answer of the route through the proxy, waiting out a worker that is
# still starting.
serve() {
  local answer
  for _ in $(seq 1 30); do
    answer=$(curl -sk -m 10 --resolve "$name.dev.localhost:8443:127.0.0.1" \
      "https://$name.dev.localhost:8443/bench/serve" | grep '^{') && { echo "$answer"; return; }
    sleep 1
  done
  echo '{}'
}
# Sixteen requests: a worker serves two at least, a PHP-FPM process one.
most_hits() { for _ in $(seq 1 16); do serve | jq -r '.hits // 0'; done | sort -n | tail -n 1; }
# The local addresses listening on a port, one per line.
listening() { ss -ltnH "( sport = :$1 )" | awk '{print $4}' | sort -u; }
pod_state() { systemctl --user is-active "fadogen-$name-pod.service" 2>/dev/null; }

say "launch, Octane on in the Native mode"
rm -f "$release"
export FADOGEN_LINUX_BENCH_RELEASE=$release
(cd ~/fadogen/src-tauri && nohup cargo test --locked --lib "$T::linux_bench_holds_native_octane" \
  -- --ignored --nocapture --exact >"$holder" 2>&1 </dev/null &)
for _ in $(seq 1 180); do grep -q 'native octane held on\|panicked\|test result' "$holder" && break; sleep 2; done
grep '\[bench\]' "$holder" | cut -c1-400
# A panic keeps its message whole, on the lines after its location.
grep -A 4 'panicked' "$holder"
held=$(grep -o 'native octane held on [0-9]* admin [0-9]*' "$holder")
if [ -z "$held" ]; then
  bench_failed "$T::linux_bench_holds_native_octane"
  touch "$release"
  exit 1
fi
port=$(awk '{print $5}' <<<"$held"); admin=$(awk '{print $7}' <<<"$held")
echo "pod: $(pod_state)"
[ "$(pod_state)" != active ] || bench_failed "the pod of $name stopped beside its native server"

say "ports $port and $admin"
for p in "$port" "$admin"; do
  addresses=$(listening "$p")
  echo "$p: $(tr '\n' ' ' <<<"$addresses")"
  [ -n "$addresses" ] || bench_failed "port $p of the native Octane of $name listens"
  if grep -qv '^\(127\.0\.0\.1\|\[::1\]\):' <<<"$addresses"; then
    bench_failed "port $p of the native Octane of $name on the loopback only"
  fi
done

say "read through the proxy"
proxy_start
read=$(serve)
echo "$read" | cut -c1-400
[ "$(jq -r .base <<<"$read")" = "$tree" ] || bench_failed "the tree of $name served natively"
case $(jq -r .php <<<"$read") in
  8.4.*) ;;
  *) bench_failed "PHP 8.4 in the FrankenPHP of $name" ;;
esac
hits=$(most_hits)
echo "most requests one native worker served: $hits"
[ "$hits" -ge 2 ] || bench_failed "Octane workers of the native server of $name"

say "edit, reloaded by the watcher"
sed -i "s/'marker' => '[a-z]*'/'marker' => 'native'/" "$tree/routes/web.php"
marker=
for _ in $(seq 1 30); do
  marker=$(serve | jq -r .marker)
  [ "$marker" = native ] && break
  sleep 1
done
echo "marker after the edit: $marker"
[ "$marker" = native ] || bench_failed "the watcher reloads the native Octane of $name"

say "quit"
touch "$release"
for _ in $(seq 1 60); do grep -q 'test result' "$holder" && break; sleep 1; done
grep 'native octane stopped\|test result' "$holder"
grep -q 'test result: ok' "$holder" || bench_failed "$T::linux_bench_holds_native_octane"
[ -z "$(listening "$port")" ] || bench_failed "the native Octane of $name stops at quit"

say "Octane off"
bench_test "$T::linux_bench_turns_octane_off" | grep '\[bench\]\|test result' | bench_cut 300
proxy_stop
proxy_start
serve | cut -c1-400
hits=$(most_hits)
echo "most requests one PHP process served: $hits"
[ "$hits" = 1 ] || bench_failed "PHP-FPM serves $name with Octane off"
[ -z "$(listening "$port")" ] || bench_failed "no native Octane of $name with Octane off"
proxy_stop

say "Octane on, then into the Container mode"
bench_test "$T::linux_bench_turns_octane_on" | grep '\[bench\]\|test result' | bench_cut 300
[ -n "$(listening "$port")" ] || bench_failed "the native Octane of $name starts with Octane on"
bench_test "$T::linux_bench_enters_the_container_mode" | grep '\[bench\] \(enter\|log\)\|test result' | bench_cut 300
echo "pod: $(pod_state), port $port: $(listening "$port" | tr '\n' ' ')"
[ "$(pod_state)" = active ] || bench_failed "the pod of $name runs"
[ -z "$(listening "$port")" ] || bench_failed "the native Octane of $name stops before its pod starts"

say "back to native"
bench_test "$T::linux_bench_returns_to_native" | grep '\[bench\] \(return\|log\)\|test result' | bench_cut 300
echo "pod: $(pod_state), port $port: $(listening "$port" | tr '\n' ' ')"
[ "$(pod_state)" != active ] || bench_failed "the pod of $name stops on the way back"
[ -n "$(listening "$port")" ] || bench_failed "the native Octane of $name starts on the way back"
