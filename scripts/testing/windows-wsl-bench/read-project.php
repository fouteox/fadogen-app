<?php

// Reads every file under the directory given as argument, vendor included,
// and prints what it read and how long it took (issue #148).
$root = $argv[1];
$start = microtime(true);
$files = 0;
$bytes = 0;
$tree = new RecursiveIteratorIterator(
    new RecursiveDirectoryIterator($root, FilesystemIterator::SKIP_DOTS)
);
foreach ($tree as $entry) {
    if ($entry->isFile()) {
        $files++;
        $bytes += strlen((string) file_get_contents($entry->getPathname()));
    }
}
printf("%s: %d files, %d bytes, %.0f ms\n", $root, $files, $bytes, (microtime(true) - $start) * 1000);
