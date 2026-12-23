#!/bin/bash
# Usage: round-trip.sh <name> [php version]
# Seeds the native side through Laravel, enters the Container mode, reads and
# writes from the pod, returns to native and reads the native side again. The
# project takes PHP 8.4 unless a version is given. With BENCH_DROP_NATIVE_PHP=1
# the native build of that version is removed while the project runs in its
# pod, and the plan of the way back has to install it again.
set -u
name=$1; shift
export BENCH_NAME=$name BENCH_PHP=${1:-8.4}
. ~/bench-env.sh
T=commands::services::mode::linux_bench_tests
say() { printf '\n== %s\n' "$*"; }
say "seed native"
bash ~/artisan-native.sh $name migrate:fresh --force 2>&1 | grep -c DONE
bash ~/artisan-native.sh $name tinker --execute 'Illuminate\Support\Facades\Schema::create("bench_rows", function ($t) { $t->id(); $t->string("label"); }); DB::table("bench_rows")->insert([["label"=>"native-1"],["label"=>"native-2"]]); Cache::put("bench-native-key", "seeded-natively", 7200); echo "rows=".DB::table("bench_rows")->count();' | grep '^rows='
# Under SELinux the tree goes back to its home label, so the relabel read below is the app's own.
if command -v restorecon >/dev/null; then restorecon -RF ~/Sites/$name; fi
echo "label before: $(ls -Zd ~/Sites/$name)"
say "enter"
bench_test $T::linux_bench_enters_the_container_mode | grep '\[bench\] \(enter\|linger\|network\|log\)\|test result' | bench_cut 900 | tee /tmp/enter.out
grep -q 'test result: ok' /tmp/enter.out || { echo 'ENTER FAILED, stopping before any return'; exit 1; }
port=$(grep -o '127.0.0.1:[0-9]*:8080' ~/.config/containers/systemd/fadogen-$name.pod | cut -d: -f2)
say "read from the pod, port $port"
read=$(curl -s -m 10 http://127.0.0.1:$port/bench/read | grep '^{')
echo "${read:-no JSON answer}" | cut -c1-400
# The member runs the PHP line of the project, with OPcache on as natively,
# and revalidates every file of the bind-mounted tree on each request, which
# the image stopped doing by default in its v5: issue #481.
case $(jq -r .php <<<"$read" 2>/dev/null) in
  "$BENCH_PHP".*) echo "php $BENCH_PHP in the pod" ;;
  *) echo "the pod does not run PHP $BENCH_PHP"; bench_failed "PHP $BENCH_PHP in the pod of $name" ;;
esac
[ "$(jq -r .opcache_validate_timestamps <<<"$read" 2>/dev/null)" = 1 ] \
  || bench_failed "opcache.validate_timestamps of the pod of $name"
[ "$(jq -r .opcache_revalidate_freq <<<"$read" 2>/dev/null)" = 0 ] \
  || bench_failed "opcache.revalidate_freq of the pod of $name"
[ "$(jq -r .opcache_enabled <<<"$read" 2>/dev/null)" = true ] \
  || bench_failed "OPcache in the pod of $name"
echo "label after: $(ls -Zd ~/Sites/$name)"
say "write from the pod"
curl -s -m 10 http://127.0.0.1:$port/bench/write/pod | grep '^{' | cut -c1-300 || echo 'no JSON answer'
ls -ln ~/Sites/$name/storage/app/bench-pod.txt
(cd ~/fadogen/src-tauri && cargo build --locked -q -p fadogen-shim)
target=$(cd ~/fadogen/src-tauri && cargo metadata --format-version 1 --no-deps | jq -r .target_directory)
shim=$FADOGEN_LINUX_BENCH_DATA/shell/bin/php
install -D "$target/debug/fadogen-shim" "$shim"
# The suite of a stock Laravel empties the database it runs on: the SQLite in
# memory its phpunit.xml names, never the one the project develops on.
say "the test suite from a terminal of the project"
cat >~/Sites/$name/tests/Feature/BenchDatabaseTest.php <<'PHP'
<?php

namespace Tests\Feature;

use Illuminate\Foundation\Testing\RefreshDatabase;
use Illuminate\Support\Facades\DB;
use Tests\TestCase;

class BenchDatabaseTest extends TestCase
{
    use RefreshDatabase;

    public function test_it_runs_on_the_database_of_phpunit_xml(): void
    {
        $this->assertSame('sqlite', DB::getDriverName());
        $this->assertSame(':memory:', DB::getDatabaseName());
    }
}
PHP
(cd ~/Sites/$name && "$shim" artisan test --filter=BenchDatabaseTest </dev/null) 2>&1 | tail -n 12 | tee /tmp/suite.out
grep -q '1 passed' /tmp/suite.out || bench_failed "the test suite of $name in its pod"
rows=$(curl -s -m 10 http://127.0.0.1:$port/bench/read | grep '^{' | jq -c .rows 2>/dev/null)
echo "rows after the suite: $rows"
[ "$rows" = '["native-1","native-2","pod"]' ] || bench_failed "the development database of $name after its test suite"
if [ "${BENCH_DROP_NATIVE_PHP:-}" = 1 ]; then
  say "remove the native PHP $BENCH_PHP"
  bench_test $T::linux_bench_removes_the_native_php_of_the_project | grep '\[bench\]\|test result' | bench_cut 300
  # The host holds no PHP of the line any more: a terminal in the project
  # reaches its line through the shim, which runs it in the PHP member of
  # the pod, from the directory the terminal is in (ADR 0026).
  say "php from a terminal of the project"
  echo "index: $(tr '\0' ' ' <"$FADOGEN_LINUX_BENCH_DATA/shell/projects")"
  terminal=$(cd ~/Sites/$name/app && "$shim" -r 'echo PHP_VERSION, " ", getcwd();' </dev/null 2>&1)
  echo "terminal: $terminal"
  case $terminal in
    "$BENCH_PHP".*" $HOME/Sites/$name/app") echo "php $BENCH_PHP of the pod in the terminal" ;;
    *) bench_failed "the terminal of $name runs PHP $BENCH_PHP in its pod" ;;
  esac
fi
say "return"
bash ~/return-to-native.sh | grep '\[bench\] \(plan\|return\|instances\|log\)\|test result' | bench_cut 300 | tee /tmp/return.out
if [ "${BENCH_DROP_NATIVE_PHP:-}" = 1 ] && ! grep -Fq "php_install: Some(\"$BENCH_PHP\")" /tmp/return.out; then
  echo "the plan of the way back installs no PHP $BENCH_PHP"
  bench_failed "the plan of $name installs PHP $BENCH_PHP"
fi
say "read natively"
bash ~/artisan-native.sh $name tinker --execute 'echo json_encode(["rows"=>DB::table("bench_rows")->orderBy("id")->pluck("label"), "native"=>Cache::get("bench-native-key"), "pod"=>Cache::get("bench-pod-key")]);' | grep '^{'
ls ~/fadogen-bench/app/data-backups
