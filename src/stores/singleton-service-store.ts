import i18n from "i18next";
import type { StateCreator } from "zustand";
import { createEventListener } from "@/lib/store-events";
import { MODE_CHANGED } from "@/lib/tauri-events";
import { getErrorMessage } from "@/lib/utils";

interface SingletonServiceState<T> {
  status: T | null;
  isLoading: boolean;
  isOperating: boolean;
  error: string | null;
}

interface SingletonServiceActions<T> {
  initialize: () => Promise<void>;
  cleanup: () => void;
  refresh: () => Promise<void>;
  setStatus: (status: T | null) => void;
  setError: (error: string | null) => void;
  setOperating: (operating: boolean) => void;
}

export type SingletonServiceStore<T> = SingletonServiceState<T> & SingletonServiceActions<T>;

export function createSingletonServiceStore<T>(
  getStatus: () => Promise<T>,
): StateCreator<SingletonServiceStore<T>> {
  return (set, get) => {
    const onModeChanged = createEventListener(MODE_CHANGED, async () => {
      if (get().status !== null) {
        await get().refresh();
      }
    });

    return {
      status: null,
      isLoading: true,
      isOperating: false,
      error: null,

      initialize: async () => {
        if (get().status !== null) {
          set({ isLoading: false });
          return;
        }
        await get().refresh();
        await onModeChanged.setup();
      },

      cleanup: () => {
        onModeChanged.cleanup();
      },

      refresh: async () => {
        const hasData = get().status !== null;
        set({ isLoading: !hasData, error: null });
        try {
          const response = await getStatus();
          set({ status: response, isLoading: false });
        } catch (err) {
          set({
            error: getErrorMessage(err, i18n.t("An error occurred. Please try again.")),
            isLoading: false,
          });
        }
      },

      setStatus: (status) => set({ status }),
      setError: (error) => set({ error }),
      setOperating: (operating) => set({ isOperating: operating }),
    };
  };
}
