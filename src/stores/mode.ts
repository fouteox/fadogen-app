import i18n from "i18next";
import { create } from "zustand";
import { getModeStatus, getTraefikLogs, switchDevMode } from "@/lib/api";
import { createEventListener } from "@/lib/store-events";
import { MODE_CHANGED } from "@/lib/tauri-events";
import { getErrorMessage } from "@/lib/utils";
import { MAX_LOG_LINES } from "@/lib/constants";
import { DEV_MODE, type DevMode, type ModeStatus } from "@/types";

interface ModeState {
  status: ModeStatus | null;
  isLoading: boolean;
  isSwitching: boolean;
  error: string | null;
  traefikLogs: string[];
  showTraefikLogs: boolean;
}

interface ModeActions {
  initialize: () => Promise<void>;
  switchMode: (mode: DevMode) => Promise<void>;
  refresh: () => Promise<void>;
  cleanup: () => void;
  addTraefikLog: (line: string) => void;
  clearTraefikLogs: () => void;
  toggleTraefikLogs: () => void;
}

export const useModeStore = create<ModeState & ModeActions>()((set, get) => {
  const onModeChanged = createEventListener(MODE_CHANGED, async () => {
    await get().refresh();
  });

  return {
    status: null,
    isLoading: true,
    isSwitching: false,
    error: null,
    traefikLogs: [],
    showTraefikLogs: false,

    initialize: async () => {
      if (get().status !== null) {
        set({ isLoading: false });
        return;
      }

      try {
        set({ isLoading: true, error: null });

        const status = await getModeStatus();

        let traefikLogs: string[] = [];
        if (status.currentMode === DEV_MODE.DOCKER && status.traefikRunning) {
          traefikLogs = await getTraefikLogs();
        }

        set({ status, isLoading: false, traefikLogs });

        await onModeChanged.setup();
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to get mode status")
        );
        set({ isLoading: false, error: message });
      }
    },

    switchMode: async (mode: DevMode) => {
      const { status } = get();
      if (status?.currentMode === mode) return;

      if (mode === DEV_MODE.DOCKER) {
        if (!status?.dockerRunning) {
          set({ error: i18n.t("Docker daemon is not running") });
          return;
        }
        if (!status?.composeAvailable) {
          set({ error: i18n.t("Docker Compose is not available") });
          return;
        }
      }

      try {
        set({ isSwitching: true, error: null });
        await switchDevMode(mode);
        await get().refresh();
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to switch mode")
        );
        set({ error: message });
      } finally {
        set({ isSwitching: false });
      }
    },

    refresh: async () => {
      try {
        const status = await getModeStatus();
        set({ status, error: null });
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to refresh mode status")
        );
        set({ error: message });
      }
    },

    cleanup: () => {
      onModeChanged.cleanup();
    },

    addTraefikLog: (line: string) => {
      set((state) => ({
        traefikLogs: [...state.traefikLogs, line].slice(-MAX_LOG_LINES),
      }));
    },

    clearTraefikLogs: () => {
      set({ traefikLogs: [] });
    },

    toggleTraefikLogs: () => {
      set((state) => ({ showTraefikLogs: !state.showTraefikLogs }));
    },
  };
});
