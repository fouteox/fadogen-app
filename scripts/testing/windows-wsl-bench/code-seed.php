<?php

// Seeds the native side of the Windows code bench, issue #233, with the
// native PHP of the app: the database, a table of rows and a cache key.

$pdo = new PDO('mysql:host=127.0.0.1;port=3306', 'root', '');
$pdo->exec('CREATE DATABASE IF NOT EXISTS benchmaria');

require __DIR__.'/vendor/autoload.php';
$app = require __DIR__.'/bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();

use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Schema;

Schema::dropIfExists('bench_rows');
Schema::create('bench_rows', function ($table) {
    $table->id();
    $table->string('label');
});
DB::table('bench_rows')->insert([['label' => 'native-1'], ['label' => 'native-2']]);
Cache::put('bench-native-key', 'seeded-natively', 7200);
echo 'rows='.DB::table('bench_rows')->count(), PHP_EOL;
