import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import i18n from "i18next";
import { create } from "zustand";
import { getCaddyLogs, getCaddyStatus, startCaddy, stopCaddy } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import { CADDY_STATUS, type CaddyStatus } from "@/types";

let unlistenModeChanged: UnlistenFn | null = null;
let unlistenServicesReady: UnlistenFn | null = null;

const MAX_LOG_LINES = 100;

interface CaddyState {
  status: CaddyStatus | null;
  isLoading: boolean;
  error: string | null;
  logs: string[];
  showLogs: boolean;

  initialize: () => Promise<void>;
  cleanup: () => void;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  addLog: (line: string) => void;
  clearLogs: () => void;
  toggleLogs: () => void;
}

export const useCaddyStore = create<CaddyState>()((set, get) => ({
  status: null,
  isLoading: true,
  error: null,
  logs: [],
  showLogs: false,

  initialize: async () => {
    if (get().status !== null) {
      set({ isLoading: false });
      return;
    }

    try {
      set({ isLoading: true });
      const [response, logs] = await Promise.all([getCaddyStatus(), getCaddyLogs()]);
      set((state) => ({
        status: response.status,
        isLoading: false,
        logs,
        error: response.startupError
          ? getErrorMessage(response.startupError, i18n.t("An error occurred. Please try again."))
          : state.error,
      }));

      if (!unlistenModeChanged) {
        unlistenModeChanged = await listen("mode:changed", async () => {
          const { status } = await getCaddyStatus();
          set({ status });
        });
      }

      if (!unlistenServicesReady) {
        unlistenServicesReady = await listen("services:ready", async () => {
          const response = await getCaddyStatus();
          set({
            status: response.status,
            error: response.startupError
              ? getErrorMessage(response.startupError, i18n.t("An error occurred. Please try again."))
              : null,
          });
        });
      }
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("An error occurred. Please try again."));
      set({ status: CADDY_STATUS.STOPPED, isLoading: false, error: message });
    }
  },

  cleanup: () => {
    if (unlistenModeChanged) {
      unlistenModeChanged();
      unlistenModeChanged = null;
    }
    if (unlistenServicesReady) {
      unlistenServicesReady();
      unlistenServicesReady = null;
    }
  },

  start: async () => {
    try {
      set({ isLoading: true, error: null });
      await startCaddy();
      set({ status: CADDY_STATUS.RUNNING, isLoading: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to start Caddy"));
      set({ isLoading: false, error: message });
    }
  },

  stop: async () => {
    try {
      set({ isLoading: true, error: null });
      await stopCaddy();
      set({ status: CADDY_STATUS.STOPPED, isLoading: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to stop Caddy"));
      set({ isLoading: false, error: message });
    }
  },

  addLog: (line: string) => {
    set((state) => ({
      logs: [...state.logs, line].slice(-MAX_LOG_LINES),
    }));
  },

  clearLogs: () => {
    set({ logs: [] });
  },

  toggleLogs: () => {
    set((state) => ({ showLogs: !state.showLogs }));
  },
}));
