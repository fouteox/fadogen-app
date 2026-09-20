import type { NativeBuilds } from "@/bindings";

/** What the metadata serves on Windows: a Redis, and none of the three. */
export const WINDOWS_BUILDS: NativeBuilds = { valkey: false, typesense: false, garage: false };
/** What it serves on macOS: every build. */
export const MACOS_BUILDS: NativeBuilds = { valkey: true, typesense: true, garage: true };

type PlatformName = "macos" | "windows" | "linux";

type OsPluginWindow = { __TAURI_OS_PLUGIN_INTERNALS__?: { platform: PlatformName } };

/**
 * Names the platform `@tauri-apps/plugin-os` reports: its `platform()` reads
 * this global, which the plugin's init script sets in the real webview.
 * Returns the undo, which puts back what the call found, for an `afterEach`.
 */
export function mockPlatform(platform: PlatformName): () => void {
  const target = window as unknown as OsPluginWindow;
  const found = target.__TAURI_OS_PLUGIN_INTERNALS__;
  target.__TAURI_OS_PLUGIN_INTERNALS__ = { platform };
  return () => {
    if (found === undefined) delete target.__TAURI_OS_PLUGIN_INTERNALS__;
    else target.__TAURI_OS_PLUGIN_INTERNALS__ = found;
  };
}
