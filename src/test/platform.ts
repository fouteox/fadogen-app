type PlatformName = "macos" | "windows" | "linux";

type OsPluginWindow = { __TAURI_OS_PLUGIN_INTERNALS__?: { platform: PlatformName } };

/**
 * Names the platform `@tauri-apps/plugin-os` reports: its `platform()` reads
 * this global, which the plugin's init script sets in the real webview.
 * Returns the undo, for an `afterEach`.
 */
export function mockPlatform(platform: PlatformName): () => void {
  const target = window as unknown as OsPluginWindow;
  target.__TAURI_OS_PLUGIN_INTERNALS__ = { platform };
  return () => {
    delete target.__TAURI_OS_PLUGIN_INTERNALS__;
  };
}
