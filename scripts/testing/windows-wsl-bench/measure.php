<?php

// Times one command of the placement bench of issue #225: runs it, lets its
// output through, then prints `RESULT <placement> <measure> <seconds>` with
// its exit code, the line the summary of the bench reads.
[, $placement, $measure] = $argv;
$command = implode(' ', array_map('escapeshellarg', array_slice($argv, 3)));
$start = hrtime(true);
passthru($command, $code);
printf("RESULT %s %s %.3f exit=%d\n", $placement, $measure, (hrtime(true) - $start) / 1e9, $code);
