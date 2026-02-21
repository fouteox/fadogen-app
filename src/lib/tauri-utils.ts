import type { UnlistenFn } from "@tauri-apps/api/event";

export function cleanupListeners(unlisteners: Promise<UnlistenFn>[]) {
  return () => {
    for (const p of unlisteners) {
      void p.then((unlisten) => unlisten());
    }
  };
}
