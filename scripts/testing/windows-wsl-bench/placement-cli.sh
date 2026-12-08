#!/bin/sh
# Runs in php:8.4-cli-alpine for the placement bench of issue #225: the two
# measures of the bench of #148, three rounds each, on the project at $2 as
# the placement $1 mounts it. /bench is the directory of this script.
set -u
placement=$1
root=$2
cd "$root" || exit 1
for round in 1 2 3; do
  php /bench/measure.php "$placement" read-tree php /bench/read-project.php "$root"
done
for round in 1 2 3; do
  php /bench/measure.php "$placement" artisan-version php artisan --version
done
