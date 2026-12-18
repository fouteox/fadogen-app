import { platform } from "@tauri-apps/plugin-os";

export function isMacOS(): boolean {
  return platform() === "macos";
}

export function isWindows(): boolean {
  return platform() === "windows";
}

export function isLinux(): boolean {
  return platform() === "linux";
}
