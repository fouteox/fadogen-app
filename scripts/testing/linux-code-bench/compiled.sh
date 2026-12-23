#!/bin/bash
# Usage: compiled.sh <go|rust> <name>
# An official Laravel Go or Rust starter in its pod, with a live PostgreSQL
# and a live Redis. The Rust project comes with the .env its creation writes
# and a native database the entry has to copy. The Go one is the bare clone of
# the starter, without a .env, which the first start writes, and a native
# instance that holds neither its database nor its login. Each is compiled
# in its pod, migrated there, read and written through its own framework,
# edited, compiled again by an explicit start, and returned to native with
# what it wrote. A failure is recorded for the driver, and the script ends
# without one, so the other starter still has its turn.
set -u
language=$1; name=$2
export BENCH_NAME=$name
. ~/bench-env.sh
T=commands::services::mode::linux_bench_tests
tree=$HOME/Sites/$name
member=fadogen-$name-$language
say() { printf '\n== %s\n' "$*"; }
native_psql() { ~/fadogen-bench/app/bin/postgresql/18/bin/psql -X -At -h 127.0.0.1 -p 5432 "$@"; }
rows_sql='CREATE TABLE bench_rows (id bigserial PRIMARY KEY, label text NOT NULL)'

say "tree $tree"
bash ~/compiled-tree.sh "$language" "$name" >/tmp/compiled-tree.log 2>&1 \
  || { tail -n 30 /tmp/compiled-tree.log; bench_failed "the $language starter of $name"; exit 0; }
if [ "$language" = rust ]; then
  user=root; database=$name; expected='["native-1","pod"]'
  sed -e "s|^APP_KEY=.*|APP_KEY=base64:$(head -c 32 /dev/urandom | base64)|" \
    -e "s|^DATABASE_URL=.*|DATABASE_URL=postgres://root@127.0.0.1:5432/$name|" \
    "$tree/.env.example" >"$tree/.env"
  native_psql -U root -d postgres -c "CREATE DATABASE $name"
  native_psql -U root -d "$name" -c "$rows_sql" -c "INSERT INTO bench_rows (label) VALUES ('native-1')"
else
  user=postgres; database=laravel; expected='["pod"]'
fi

# enter: the explicit start of the project page, then the readiness it polls.
enter() {
  bench_test $T::linux_bench_enters_the_container_mode | grep '\[bench\] \(enter\|log\)\|test result' | bench_cut 900 | tee /tmp/enter.out
  if grep -q 'test result: ok' /tmp/enter.out; then
    bench_test $T::linux_bench_waits_for_the_compiled_server | grep '\[bench\] \(server\|compiled\|log\)\|test result' | bench_cut 300 | tee /tmp/ready.out
    grep -q 'test result: ok' /tmp/ready.out && return
  fi
  echo "ENTER FAILED for $name"
  systemctl --user --no-pager status "$member.service" | head -n 12
  journalctl --user --no-pager -o cat -u "$member.service" | grep . | tail -n 40
  exit 0
}
get() { curl -s -m 10 "http://127.0.0.1:$port$1"; }
status() { curl -s -m 10 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$port$1"; }

say "enter"
enter
port=$(grep -o '127.0.0.1:[0-9]*:8080' ~/.config/containers/systemd/fadogen-"$name".pod | cut -d: -f2)
grep '^APP_URL=\|^DATABASE_URL=\|^REDIS_URL=' "$tree/.env"
if [ "$language" = go ]; then
  if ! grep -q '^APP_KEY=base64:.' "$tree/.env" || ! grep -qx "APP_URL=https://$name.dev.localhost" "$tree/.env"; then
    bench_failed "the .env the first start of $name writes"
  fi
fi
ls -ln "$tree/.env"
podman exec "$member" env | grep '^DATABASE_URL=\|^DB_CONNECTION=\|^REDIS_URL=\|^SERVER_\|^APP_URL='

say "migrate in the pod"
echo "before: / $(status /), /up $(status /up)"
if [ "$language" = go ]; then migrate=(go run . migrate); else migrate=(cargo run --quiet -- migrate); fi
podman exec "$member" "${migrate[@]}" 2>&1 | tail -n 5
if [ "$language" = go ]; then
  podman exec "fadogen-$name-db" psql -X -h 127.0.0.1 -U "$user" -d "$database" -c "$rows_sql"
fi

say "serve from the pod, port $port"
home=$(status /)
echo "after: / $home, version $(get /api/version)"
[ "$home" = 200 ] || bench_failed "the home page of $name with a migrated database"
get / | grep -q Welcome || bench_failed "the Inertia page of $name"
wrote=$(get /api/bench/write/pod)
echo "$wrote" | cut -c1-400
[ "$(jq -c .rows <<<"$wrote")" = "$expected" ] || bench_failed "the PostgreSQL rows of $name"
[ "$(jq -c .redis <<<"$wrote")" = '["pod"]' ] || bench_failed "the Redis list of $name"
echo "in the cache member: $(podman exec "fadogen-$name-cache" redis-cli lrange bench-labels 0 -1)"

say "edit, then compile again"
if [ "$language" = go ]; then source=$tree/routes/api.go; else source=$tree/src/routes/api.rs; fi
sed -i 's/= "before"/= "after"/' "$source"
[ "$(get /api/bench/read | jq -r .marker)" = before ] || bench_failed "the running server of $name keeps its build"
enter
read=$(get /api/bench/read)
echo "$read" | cut -c1-400
[ "$(jq -r .marker <<<"$read")" = after ] || bench_failed "an edit of $name shows once compiled"
[ "$(jq -c .rows <<<"$read")" = "$expected" ] || bench_failed "the rows of $name after a restart"

say "return"
bench_test $T::linux_bench_returns_to_native | grep '\[bench\] \(plan\|return\|log\)\|test result' | bench_cut 600
grep '^DATABASE_URL=\|^REDIS_URL=' "$tree/.env"
rows=$(native_psql -U root -d "$database" -c 'SELECT json_agg(label ORDER BY id) FROM bench_rows' | tr -d ' ')
echo "native rows: $rows"
[ "$rows" = "$expected" ] || bench_failed "the rows of $name back in the Native mode"
login=$(native_psql -v ON_ERROR_STOP=1 -q -U "$user" -d "$database" -c 'ALTER TABLE bench_rows ADD COLUMN note text' \
  -c "INSERT INTO bench_rows (label) VALUES ('native-2')" -c 'SELECT current_user, count(*) FROM bench_rows' 2>&1)
echo "native login of the .env: $login"
[ "$login" = "$user|$(($(jq length <<<"$expected") + 1))" ] || bench_failed "the .env login of $name back in the Native mode"
