import { listen, type EventCallback, type UnlistenFn } from "@tauri-apps/api/event";

interface ManagedListener {
  unlisten: UnlistenFn | null;
  setting_up: boolean;
}

const listeners = new Map<string, ManagedListener>();

/**
 * Sets up a Tauri event listener with dedup and error-safe cleanup.
 * The listener is identified by `key` and will only be registered once.
 * If setup fails, the flag is reset so it can be retried.
 */
export async function setupStoreEventListener<T>(
  key: string,
  eventName: string,
  handler: EventCallback<T>,
): Promise<void> {
  let entry = listeners.get(key);
  if (!entry) {
    entry = { unlisten: null, setting_up: false };
    listeners.set(key, entry);
  }

  if (entry.unlisten || entry.setting_up) return;

  entry.setting_up = true;
  try {
    entry.unlisten = await listen<T>(eventName, handler);
  } finally {
    entry.setting_up = false;
  }
}

/**
 * Removes a previously set up event listener by key.
 */
export function cleanupStoreEventListener(key: string): void {
  const entry = listeners.get(key);
  if (entry?.unlisten) {
    entry.unlisten();
    entry.unlisten = null;
    entry.setting_up = false;
  }
}
