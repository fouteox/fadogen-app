import i18n from "i18next";
import { create } from "zustand";
import { getCaddyLogs, getCaddyStatus, startCaddy, stopCaddy } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { CaddyStatus } from "@/types";

const MAX_LOG_LINES = 100;

interface CaddyState {
  status: CaddyStatus;
  isLoading: boolean;
  error: string | null;
  logs: string[];
  showLogs: boolean;

  initialize: () => Promise<void>;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  addLog: (line: string) => void;
  clearLogs: () => void;
  toggleLogs: () => void;
}

export const useCaddyStore = create<CaddyState>()((set) => ({
  status: "stopped",
  isLoading: true,
  error: null,
  logs: [],
  showLogs: false,

  initialize: async () => {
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
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("An error occurred. Please try again."));
      set({ status: "stopped", isLoading: false, error: message });
    }
  },

  start: async () => {
    try {
      set({ isLoading: true, error: null });
      await startCaddy();
      set({ status: "running", isLoading: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to start Caddy"));
      set({ isLoading: false, error: message });
    }
  },

  stop: async () => {
    try {
      set({ isLoading: true, error: null });
      await stopCaddy();
      set({ status: "stopped", isLoading: false });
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
