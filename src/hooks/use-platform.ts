import { platform } from "@tauri-apps/plugin-os";

/**
 * Returns the current platform using Tauri's native OS plugin.
 * Possible values: 'linux', 'macos', 'ios', 'freebsd', 'dragonfly',
 * 'netbsd', 'openbsd', 'solaris', 'android', 'windows'
 */
export function usePlatform() {
  return platform();
}

/**
 * Returns true if running on macOS.
 */
export function useIsMacOS(): boolean {
  return platform() === "macos";
}
