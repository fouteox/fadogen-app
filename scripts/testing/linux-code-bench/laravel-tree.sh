#!/bin/bash
# Usage: laravel-tree.sh <PHP image> <name>. Creates the Laravel tree ~/Sites/<name>
# with the Composer of the image the Container mode serves the project with.
# A download from Packagist or GitHub fails now and then: a failed attempt
# leaves its whole output here, removes its partial tree and makes way for the
# next one after a pause, three attempts in all.
set -u
image=$1; name=$2
for attempt in 1 2 3; do
  echo "== composer create-project, attempt $attempt"
  rm -rf "$HOME/Sites/$name"
  if podman run --rm --user 0:0 --security-opt label=disable -v "$HOME/Sites:$HOME/Sites" -w "$HOME/Sites" "$image" \
    composer create-project --no-interaction --no-progress laravel/laravel "$name" 2>&1; then
    exit 0
  fi
  if [ "$attempt" != 3 ]; then sleep 30; fi
done
exit 1
