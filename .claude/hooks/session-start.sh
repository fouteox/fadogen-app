#!/usr/bin/env bash
# Prepares a Claude Code cloud session to run `make verify`. A local machine
# keeps the setup its owner gave it, so the hook does nothing there.
set -euo pipefail

if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

project="${CLAUDE_PROJECT_DIR:-$(pwd)}"

# The Makefile calls vp by name, as on a machine where vite-plus is installed
# for the user. A session takes the one the frontend dependencies carry,
# through the environment file Claude Code reads before each command. Written
# before the prerequisites run, so a run cut at the hook's time limit still
# leaves vp on the PATH of the next command, the frontend dependencies being
# among the first the script installs and apt the last.
if [ -n "${CLAUDE_ENV_FILE:-}" ]; then
  line="export PATH=\"$project/node_modules/.bin:\$PATH\""
  grep -qxF "$line" "$CLAUDE_ENV_FILE" 2>/dev/null || echo "$line" >>"$CLAUDE_ENV_FILE"
fi

# Claude Code runs the hook again on /clear and on compaction, in the middle
# of a session whose machine is already prepared or still being fetched by
# the run of its start. Only a start or a resume runs the prerequisites, so
# a slow mirror never holds a cleared or compacted session.
source=
if [ ! -t 0 ]; then
  source=$(sed -n 's/.*"source" *: *"\([a-z]*\)".*/\1/p')
fi
case "$source" in
  clear | compact) exit 0 ;;
esac

"$project/scripts/prerequisites.sh" all
