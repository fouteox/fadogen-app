#!/bin/bash
# Usage: project-setup.sh <name> <db connection> <db port> <redis port>
set -eu
name=$1; connection=$2; db_port=$3; redis_port=$4
cd ~/Sites/$name
set_key() { if grep -q "^#\? \?$1=" .env; then sed -i "s|^#\? \?$1=.*|$1=$2|" .env; else printf '%s=%s\n' "$1" "$2" >> .env; fi; }
set_key APP_NAME $name
set_key DB_CONNECTION $connection
set_key DB_HOST 127.0.0.1
set_key DB_PORT $db_port
set_key DB_DATABASE $name
set_key DB_USERNAME root
set_key DB_PASSWORD ""
set_key CACHE_STORE redis
set_key SESSION_DRIVER file
set_key QUEUE_CONNECTION sync
set_key REDIS_CLIENT phpredis
set_key REDIS_HOST 127.0.0.1
set_key REDIS_PORT $redis_port
set_key MAIL_MAILER smtp
set_key MAIL_HOST 127.0.0.1
set_key MAIL_PORT 1025
cat > routes/web.php <<'PHP'
<?php

use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Mail;
use Illuminate\Support\Facades\Route;

Route::get('/', fn () => view('welcome'));

// What the bench reads of the project through its own framework.
Route::get('/bench/read', fn () => response()->json([
    'rows' => DB::table('bench_rows')->orderBy('id')->pluck('label'),
    'cache' => Cache::get('bench-native-key'),
    'pod_cache' => Cache::get('bench-pod-key'),
    'user' => trim(shell_exec('id -u').''),
    'php' => PHP_VERSION,
    'remote_addr' => request()->server('REMOTE_ADDR'),
    'opcache_validate_timestamps' => ini_get('opcache.validate_timestamps'),
    'opcache_revalidate_freq' => ini_get('opcache.revalidate_freq'),
    'opcache_enabled' => function_exists('opcache_get_status')
        && is_array($status = opcache_get_status(false)) && $status['opcache_enabled'],
]));

// What the project writes from where it runs: a row, a cache key with a
// TTL and a file in its own tree.
Route::get('/bench/write/{label}', function (string $label) {
    DB::table('bench_rows')->insert(['label' => $label]);
    Cache::put('bench-'.$label.'-key', 'written-by-'.$label, 3600);
    $file = storage_path('app/bench-'.$label.'.txt');
    return response()->json(['bytes' => file_put_contents($file, $label), 'file' => $file]);
});

// What serves the project, without its database: the PHP line, the tree
// it runs from, a marker the bench edits, and a count an Octane worker
// keeps across requests where a classic request starts again from one.
Route::get('/bench/serve', function () {
    $GLOBALS['bench_hits'] = ($GLOBALS['bench_hits'] ?? 0) + 1;
    return response()->json([
        'php' => PHP_VERSION,
        'base' => base_path(),
        'hits' => $GLOBALS['bench_hits'],
        'marker' => 'before',
    ]);
});

Route::get('/bench/mail', function () {
    Mail::raw('bench', fn ($message) => $message->to('bench@example.com')->subject('Fadogen bench'));
    return response()->json(['sent' => true, 'host' => config('mail.mailers.smtp.host')]);
});

Route::get('/bench/env', fn () => response()->json([
    'MAIL_HOST' => getenv('MAIL_HOST'), 'TYPESENSE_HOST' => getenv('TYPESENSE_HOST'),
    'AWS_ENDPOINT' => getenv('AWS_ENDPOINT'), 'REVERB_HOST' => getenv('REVERB_HOST'),
    'DB_HOST' => getenv('DB_HOST'), 'REDIS_HOST' => getenv('REDIS_HOST'),
]));
PHP
grep -n '^APP_NAME\|^DB_\|^REDIS_\|^CACHE_STORE\|^MAIL_HOST\|^MAIL_PORT' .env
