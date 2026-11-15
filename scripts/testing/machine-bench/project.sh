#!/bin/bash
# Usage: project.sh <name>
# The Laravel tree of <name> under the bench root, pointed at the native
# MariaDB 12 and Redis 8 of the bench, with the routes the note reads. The
# first tree comes from Composer in the bench Machine, the next ones are
# copies of it.
set -euo pipefail
export BENCH_NAME=$1
. "$(dirname "$0")/env.sh"
name=$1
sites=$FMB_ROOT/Sites
mkdir -p "$sites"
if [ ! -d "$sites/$name" ]; then
  if [ -d "$sites/benchmaria" ]; then
    cp -a "$sites/benchmaria" "$sites/$name"
  else
    podman run --rm --user 0:0 -v "$sites:$sites" -w "$sites" "$FMB_PHP_IMAGE" \
      composer create-project --no-interaction --quiet laravel/laravel "$name" 2>&1 | tail -1
  fi
fi
cd "$sites/$name"
set_key() {
  if grep -q "^#\{0,1\} \{0,1\}$1=" .env; then
    perl -pi -e "s|^#? ?$1=.*|$1=$2|" .env
  else
    printf '%s=%s\n' "$1" "$2" >>.env
  fi
}
set_key APP_NAME "$name"
set_key DB_CONNECTION mariadb
set_key DB_HOST 127.0.0.1
set_key DB_PORT 3306
set_key DB_DATABASE "$name"
set_key DB_USERNAME root
set_key DB_PASSWORD ""
set_key CACHE_STORE redis
set_key SESSION_DRIVER file
set_key QUEUE_CONNECTION sync
set_key REDIS_CLIENT phpredis
set_key REDIS_HOST 127.0.0.1
set_key REDIS_PORT 6379
cat >routes/web.php <<'PHP'
<?php

use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Route;
use Illuminate\Support\Facades\Schema;

Route::get('/', fn () => view('welcome'));

// What the bench reads of the project through its own framework.
Route::get('/bench/read', fn () => response()->json([
    'rows' => DB::table('bench_rows')->orderBy('id')->pluck('label'),
    'big_rows' => Schema::hasTable('big_rows') ? DB::table('big_rows')->count() : null,
    'cache' => Cache::get('bench-native-key'),
    'pod_cache' => Cache::get('bench-pod-key'),
]));

// What the project writes from where it runs: a row and a cache key.
Route::get('/bench/write/{label}', function (string $label) {
    DB::table('bench_rows')->insert(['label' => $label]);
    Cache::put('bench-'.$label.'-key', 'written-by-'.$label, 3600);
    return response()->json(['written' => $label]);
});
PHP
mariadb_native -e "CREATE DATABASE IF NOT EXISTS \`$name\`"
artisan_native migrate:fresh --force 2>&1 | grep -c DONE
artisan_native tinker --execute 'Illuminate\Support\Facades\Schema::create("bench_rows", function ($t) { $t->id(); $t->string("label"); }); DB::table("bench_rows")->insert([["label"=>"native-1"],["label"=>"native-2"]]); Cache::put("bench-native-key", "seeded-natively", 7200); echo "rows=".DB::table("bench_rows")->count();' | grep '^rows='
