#!/bin/bash
# Tauri invokes cargo run for every restart. Cargo passes us the newly
# linked executable and its arguments, before any Keychain access.
set -euo pipefail

app=$1
shift
identity=${FADOGEN_DEV_SIGNING_IDENTITY:-}
unset FADOGEN_DEV_SIGNING_IDENTITY
if [[ -n "$identity" && "$app" == */debug/fadogen ]]; then
  # Only an explicit certificate fingerprint is accepted. An ad hoc
  # signature changes its designated requirement on every relink.
  if [[ ! "$identity" =~ ^[[:xdigit:]]{40}$ ]]; then
    echo 'FADOGEN_DEV_SIGNING_IDENTITY must be the 40-digit certificate fingerprint from security find-identity -v -p codesigning.' >&2
    exit 1
  fi
  /usr/bin/codesign --force --timestamp=none --identifier app.fadogen.app.dev --sign "$identity" "$app"
fi
exec "$app" "$@"
