import i18n from "i18next";
import { create } from "zustand";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { getModeStatus, getTraefikLogs, switchDevMode } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import { DEV_MODE, type DevMode, type ModeStatus } from "@/types";

const MAX_LOG_LINES = 100;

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

let unlistenModeChanged: UnlistenFn | null = null;

export const useModeStore = create<ModeState & ModeActions>()((set, get) => ({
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

      if (!unlistenModeChanged) {
        unlistenModeChanged = await listen<DevMode>("mode:changed", async () => {
          await get().refresh();
        });
      }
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
    if (unlistenModeChanged) {
      unlistenModeChanged();
      unlistenModeChanged = null;
    }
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
}));
