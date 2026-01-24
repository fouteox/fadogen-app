import i18n from "i18next";
import { create } from "zustand";
import { getCaddyStatus, startCaddy, stopCaddy } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { CaddyStatus } from "@/types";

interface CaddyState {
  status: CaddyStatus;
  isLoading: boolean;
  error: string | null;

  initialize: () => Promise<void>;
  start: () => Promise<void>;
  stop: () => Promise<void>;
}

export const useCaddyStore = create<CaddyState>()((set) => ({
  status: "stopped",
  isLoading: true,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true });
      const response = await getCaddyStatus();
      set((state) => ({
        status: response.status,
        isLoading: false,
        // Préserver l'erreur locale si le backend n'en a pas
        error: response.startupError
          ? getErrorMessage(response.startupError, i18n.t("An error occurred. Please try again."))
          : state.error,
      }));
    } catch (error) {
      set({
        status: "stopped",
        isLoading: false,
        error: getErrorMessage(error, i18n.t("An error occurred. Please try again.")),
      });
    }
  },

  start: async () => {
    try {
      set({ isLoading: true, error: null });
      await startCaddy();
      set({ status: "running", isLoading: false });
    } catch (error) {
      set({
        isLoading: false,
        error: getErrorMessage(error, i18n.t("Failed to start {{service}}", { service: "Caddy" })),
      });
    }
  },

  stop: async () => {
    try {
      set({ isLoading: true, error: null });
      await stopCaddy();
      set({ status: "stopped", isLoading: false });
    } catch (error) {
      set({
        isLoading: false,
        error: getErrorMessage(error, i18n.t("Failed to stop {{service}}", { service: "Caddy" })),
      });
    }
  },
}));
