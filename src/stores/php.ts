import i18n from "i18next";
import { create } from "zustand";
import {
  listPhpVersions,
  downloadPhpVersion,
  updatePhpVersion,
  removePhpVersion,
  setDefaultPhpVersion,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { PhpVersion, DownloadProgress } from "@/types";

// Helper pour charger et trier les versions (DRY)
const loadVersions = async (checkUpdates = false) => {
  const versions = await listPhpVersions(checkUpdates);
  return versions.sort((a, b) => b.version.localeCompare(a.version));
};

interface PhpState {
  versions: PhpVersion[];
  isLoading: boolean;
  isRefreshing: boolean;
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  error: string | null;

  initialize: () => Promise<void>;
  reload: () => Promise<void>;
  refresh: () => Promise<void>;
  download: (version: string) => Promise<void>;
  update: (version: string) => Promise<void>;
  remove: (version: string) => Promise<void>;
  setDefault: (version: string) => Promise<void>;
  setDownloadProgress: (progress: DownloadProgress) => void;
  completeDownload: () => Promise<void>;
}

export const usePhpStore = create<PhpState>()((set, get) => ({
  versions: [],
  isLoading: true,
  isRefreshing: false,
  isOperating: false,
  downloadProgress: null,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const versions = await loadVersions();
      set({ versions, isLoading: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load PHP versions"));
      set({ isLoading: false, error: message });
    }
  },

  reload: async () => {
    try {
      const versions = await loadVersions();
      set({ versions });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load PHP versions"));
      set({ error: message });
    }
  },

  refresh: async () => {
    try {
      set({ isRefreshing: true });
      const versions = await loadVersions(true);
      set({ versions, isRefreshing: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load PHP versions"));
      set({ error: message, isRefreshing: false });
    }
  },

  download: async (version: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await downloadPhpVersion(version);
      // Don't set isOperating to false here - wait for php-download-complete event
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to download PHP {{version}}", { version }));
      set({ isOperating: false, downloadProgress: null, error: message });
    }
  },

  update: async (version: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await updatePhpVersion(version);
      // Don't set isOperating to false here - wait for php-download-complete event
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to update PHP {{version}}", { version }));
      set({ isOperating: false, downloadProgress: null, error: message });
    }
  },

  remove: async (version: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await removePhpVersion(version);
      await get().reload();
      set({ isOperating: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to remove PHP {{version}}", { version }));
      set({ isOperating: false, error: message });
    }
  },

  setDefault: async (version: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await setDefaultPhpVersion(version);
      await get().reload();
      set({ isOperating: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to set PHP {{version}} as default", { version }));
      set({ isOperating: false, error: message });
    }
  },

  setDownloadProgress: (progress: DownloadProgress) => {
    set({ downloadProgress: progress });
  },

  completeDownload: async () => {
    set({ isOperating: false, downloadProgress: null });
    await get().reload();
  },
}));
