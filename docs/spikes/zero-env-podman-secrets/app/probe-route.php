// PROTOTYPE — route sonde ajoutee a routes/web.php : prouve d'ou vient la
// configuration sans jamais imprimer un secret (empreintes seulement).
Route::get('/probe', function () {
    $fp = fn (?string $v) => $v === null || $v === '' ? 'ABSENT' : substr(hash('sha256', $v), 0, 12);
    return response()->json([
        'env_file_present' => file_exists(base_path('.env')),
        'config_cached' => app()->configurationIsCached(),
        'app_key_fp' => $fp(config('app.key')),
        'db_password_fp' => $fp(config('database.connections.pgsql.password')),
        'app_name' => config('app.name'),
        'app_env' => config('app.env'),
        'getenv_works' => getenv('APP_NAME') !== false,
    ]);
});
