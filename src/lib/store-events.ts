import { listen, type EventCallback, type UnlistenFn } from "@tauri-apps/api/event";

interface EventListener {
  setup: () => Promise<void>;
  cleanup: () => void;
}

export function createEventListener<T>(
  eventName: string,
  handler: EventCallback<T>,
): EventListener {
  let unlisten: UnlistenFn | null = null;
  let settingUp = false;

  return {
    setup: async () => {
      if (unlisten || settingUp) return;
      settingUp = true;
      try {
        unlisten = await listen<T>(eventName, handler);
      } finally {
        settingUp = false;
      }
    },
    cleanup: () => {
      unlisten?.();
      unlisten = null;
    },
  };
}
