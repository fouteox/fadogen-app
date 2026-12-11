<?php

use Illuminate\Support\Facades\Route;

Route::get('/', fn () => 'home');

// A worker keeps its state between requests: the same process answers, and
// its count goes on.
Route::get('/bench/worker', function () {
    static $hits = 0;
    $hits++;

    return response()->json([
        'sapi' => PHP_SAPI,
        'pid' => getmypid(),
        'hits' => $hits,
        'php' => PHP_VERSION,
        'zts' => PHP_ZTS,
    ]);
});

Route::get('/bench/extensions', fn () => response()->json([
    'extensions' => get_loaded_extensions(),
    'zend' => get_loaded_extensions(true),
]));
