#!/usr/bin/env bash
# Signs all Mach-O executables in src-tauri/resources/ for macOS notarization.
# Tauri's bundler does NOT sign files in Contents/Resources/, so we must sign
# them before bundling via beforeBundleCommand.
#
# Only runs on macOS (TAURI_ENV_PLATFORM=darwin). No-op on other platforms.

set -euo pipefail

if [ "${TAURI_ENV_PLATFORM:-}" != "darwin" ]; then
  echo "[sign-resources] Skipping: not macOS (platform=${TAURI_ENV_PLATFORM:-unknown})"
  exit 0
fi

IDENTITY="${APPLE_SIGNING_IDENTITY:-}"
if [ -z "$IDENTITY" ]; then
  echo "[sign-resources] Skipping: APPLE_SIGNING_IDENTITY not set"
  exit 0
fi

RESOURCES_DIR="src-tauri/resources"

# Top-level files only: resources/licenses/ holds the license texts, which are
# bundled as they are and never signed.

signed=0
for file in "$RESOURCES_DIR"/*; do
  [ -f "$file" ] || continue

  # Only sign Mach-O executables
  if file "$file" | grep -q "Mach-O"; then
    echo "[sign-resources] Signing $(basename "$file")"
    codesign --force --options runtime --timestamp --sign "$IDENTITY" "$file"
    signed=$((signed + 1))
  fi
done

echo "[sign-resources] Signed $signed binaries"
