#!/bin/bash
# Usage: spaced.sh <name> <directory> [octane]
# A Laravel tree whose path holds a space, ~/Sites/<directory>, copied from
# the first one without a database or a cache of its own, so its pod is the
# PHP member alone. It enters the Container mode, served classically or,
# with `octane`, by Octane, and the bench reads it from the published port:
# the PHP line, the tree it runs from, and an edit of a route. A classic
# request shows the edit at once. Octane workers keep the code they loaded
# until octane:reload, which the app drives as its watcher does on a save.
# The project then returns to native.
set -u
name=$1; dir=$2
octane=; if [ "${3:-}" = octane ]; then octane=1; fi
export BENCH_NAME=$name BENCH_DIR=$dir BENCH_OCTANE=$octane
. ~/bench-env.sh
T=commands::services::mode::linux_bench_tests
tree=$HOME/Sites/$dir
image=docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4
say() { printf '\n== %s\n' "$*"; }
in_image() { podman run --rm --user 0:0 --security-opt label=disable -v "$tree:$tree" -w "$tree" "$image" "$@" 2>&1; }

say "tree $tree"
rm -rf "$tree"
cp -a ~/Sites/benchmaria "$tree"
sed -i -e "s|^APP_NAME=.*|APP_NAME=$name|" -e 's|^DB_CONNECTION=.*|DB_CONNECTION=sqlite|' \
  -e 's|^CACHE_STORE=.*|CACHE_STORE=file|' "$tree/.env"
if [ -n "$octane" ]; then
  in_image composer require laravel/octane --no-interaction --no-progress | tail -n 3
  in_image php artisan octane:install --server=frankenphp --no-interaction | tail -n 3
  [ -f "$tree/config/octane.php" ] || bench_failed "Octane installed in $name"
fi

say "enter"
bench_test $T::linux_bench_enters_the_container_mode | grep '\[bench\] \(enter\|log\)\|test result' | bench_cut 900 | tee /tmp/enter.out
grep -q 'test result: ok' /tmp/enter.out || { echo "ENTER FAILED for $name"; exit 1; }
port=$(grep -o '127.0.0.1:[0-9]*:8080' ~/.config/containers/systemd/fadogen-"$name".pod | cut -d: -f2)

# A JSON answer of the route, waiting out a worker that is still starting.
serve() {
  local answer
  for _ in $(seq 1 30); do
    answer=$(curl -s -m 10 "http://127.0.0.1:$port/bench/serve" | grep '^{') && { echo "$answer"; return; }
    sleep 1
  done
  echo '{}'
}

say "read from the pod, port $port"
read=$(serve)
echo "$read" | cut -c1-400
[ "$(jq -r .base <<<"$read")" = "$tree" ] || bench_failed "the tree of $name, its path holding a space"
case $(jq -r .php <<<"$read") in
  8.4.*) ;;
  *) bench_failed "PHP 8.4 in the pod of $name" ;;
esac
if [ -n "$octane" ]; then
  # Sixteen requests to fewer workers: one of them serves two at least,
  # which a classic request, starting again from one, never counts.
  hits=$(for _ in $(seq 1 16); do serve | jq -r '.hits // 0'; done | sort -n | tail -n 1)
  echo "most requests one Octane worker served: $hits"
  [ "$hits" -ge 2 ] || bench_failed "Octane workers in the pod of $name"
fi

say "edit"
sed -i "s/'marker' => 'before'/'marker' => 'after'/" "$tree/routes/web.php"
if [ -n "$octane" ]; then
  echo "marker before the reload: $(serve | jq -r .marker)"
  bench_test $T::linux_bench_reloads_octane | grep '\[bench\] octane\|test result'
  sleep 2
fi
marker=$(serve | jq -r .marker)
echo "marker after the edit: $marker"
[ "$marker" = after ] || bench_failed "an edit of $name shows"

say "return"
bench_test $T::linux_bench_returns_to_native | grep '\[bench\] \(return\|log\)\|test result' | bench_cut 300
