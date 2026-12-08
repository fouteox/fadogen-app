<?php

// Says what OPcache holds in the server that answers the request, dropped in
// the public directory of the Laravel of the placement bench of issue #225.
header('Content-Type: text/plain');
$status = function_exists('opcache_get_status') ? opcache_get_status(false) : false;
printf(
    "opcache.enable=%s enabled=%s cached_scripts=%s validate_timestamps=%s revalidate_freq=%s realpath_cache_size=%s\n",
    var_export(ini_get('opcache.enable'), true),
    var_export(is_array($status) && $status['opcache_enabled'], true),
    is_array($status) ? $status['opcache_statistics']['num_cached_scripts'] : 0,
    var_export(ini_get('opcache.validate_timestamps'), true),
    var_export(ini_get('opcache.revalidate_freq'), true),
    var_export(ini_get('realpath_cache_size'), true),
);
