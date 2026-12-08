<?php

// The routes of the Laravel tree of the Windows code bench, issue #233,
// copied over routes/web.php by code.ps1.

use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Route;

Route::get('/', fn () => view('welcome'));

// The peer address the native MariaDB of the host sees for a connection
// the pod opens through the host gateway, the address the pod is given for
// the shared services. A refusal names the peer too.
function bench_native_peer(): string
{
    $gateway = getenv('MAIL_HOST') ?: '192.168.127.254';
    try {
        $pdo = new PDO("mysql:host={$gateway};port=3306", 'root', '', [PDO::ATTR_TIMEOUT => 5]);

        return $gateway.' sees '.$pdo->query('SELECT host FROM information_schema.processlist WHERE id = CONNECTION_ID()')->fetchColumn();
    } catch (Throwable $e) {
        return $gateway.' refused: '.$e->getMessage();
    }
}

// What the bench reads of the project through its own framework.
Route::get('/bench/read', fn () => response()->json([
    'rows' => DB::table('bench_rows')->orderBy('id')->pluck('label'),
    'cache' => Cache::get('bench-native-key'),
    'user' => trim(shell_exec('id -u').''),
    'php' => PHP_VERSION,
    'remote_addr' => request()->server('REMOTE_ADDR'),
    'db_host' => config('database.connections.mariadb.host'),
    'db_peer' => DB::selectOne('SELECT host FROM information_schema.processlist WHERE id = CONNECTION_ID()')->host,
    'native_db_peer' => bench_native_peer(),
]));

// What the project writes from where it runs: a row, a cache key with a
// TTL and a file in its own tree.
Route::get('/bench/write/{label}', function (string $label) {
    DB::table('bench_rows')->insert(['label' => $label]);
    Cache::put('bench-'.$label.'-key', 'written-by-'.$label, 3600);
    $file = storage_path('app/bench-'.$label.'.txt');

    return response()->json(['bytes' => file_put_contents($file, $label), 'file' => $file]);
});

// What serves the project, without its database.
Route::get('/bench/serve', fn () => response()->json([
    'php' => PHP_VERSION,
    'base' => base_path(),
]));
