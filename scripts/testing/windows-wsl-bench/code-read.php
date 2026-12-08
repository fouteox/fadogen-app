<?php

// Reads the native side of the Windows code bench, issue #233, once a
// project is back from its pod: the rows, the native cache key, and the
// cache key the pod wrote under the label given as the first argument.

require __DIR__.'/vendor/autoload.php';
$app = require __DIR__.'/bootstrap/app.php';
$app->make(Illuminate\Contracts\Console\Kernel::class)->bootstrap();

use Illuminate\Support\Facades\Cache;
use Illuminate\Support\Facades\DB;

$label = $argv[1];
echo json_encode([
    'rows' => DB::table('bench_rows')->orderBy('id')->pluck('label'),
    'native' => Cache::get('bench-native-key'),
    'pod' => Cache::get('bench-'.$label.'-key'),
]), PHP_EOL;
