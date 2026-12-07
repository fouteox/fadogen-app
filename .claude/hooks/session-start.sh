#!/usr/bin/env bash
# Prepares a Claude Code cloud session to run `make verify`. A local machine
# keeps the setup its owner gave it, so the hook does nothing there.
set -euo pipefail

if [ "${CLAUDE_CODE_REMOTE:-}" != "true" ]; then
  exit 0
fi

project="${CLAUDE_PROJECT_DIR:-$(pwd)}"
"$project/scripts/prerequisites.sh" all

# The Makefile calls vp by name, as on a machine where vite-plus is installed
# for the user. A session takes the one the frontend dependencies carry,
# through the environment file Claude Code reads before each command.
if [ -n "${CLAUDE_ENV_FILE:-}" ]; then
  line="export PATH=\"$project/node_modules/.bin:\$PATH\""
  grep -qxF "$line" "$CLAUDE_ENV_FILE" 2>/dev/null || echo "$line" >>"$CLAUDE_ENV_FILE"
fi
