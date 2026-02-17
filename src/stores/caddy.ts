import i18n from "i18next";
import { create } from "zustand";
import { getCaddyLogs, getCaddyStatus, startCaddy, stopCaddy } from "@/lib/api";
import { createEventListener } from "@/lib/store-events";
import { MODE_CHANGED, SERVICES_READY } from "@/lib/tauri-events";
import { getErrorMessage } from "@/lib/utils";
import { MAX_LOG_LINES } from "@/lib/constants";
import { CADDY_STATUS, type CaddyStatus } from "@/types";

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

export const useCaddyStore = create<CaddyState>()((set, get) => {
  const onModeChanged = createEventListener(MODE_CHANGED, async () => {
    const { status } = await getCaddyStatus();
    set({ status });
  });

  const onServicesReady = createEventListener(SERVICES_READY, async () => {
    const response = await getCaddyStatus();
    set({
      status: response.status,
      error: response.startupError
        ? getErrorMessage(response.startupError, i18n.t("An error occurred. Please try again."))
        : null,
    });
  });

  return {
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

        await onModeChanged.setup();
        await onServicesReady.setup();
      } catch (error) {
        const message = getErrorMessage(error, i18n.t("An error occurred. Please try again."));
        set({ status: CADDY_STATUS.STOPPED, isLoading: false, error: message });
      }
    },

    cleanup: () => {
      onModeChanged.cleanup();
      onServicesReady.cleanup();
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
  };
});
