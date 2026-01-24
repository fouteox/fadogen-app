import i18n from "i18next";
import { create } from "zustand";
import {
  listPhpVersions,
  downloadPhpVersion,
  updatePhpVersion,
  removePhpVersion,
  setDefaultPhpVersion,
  getComposerInfo,
  updateComposer as updateComposerApi,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { PhpVersion, DownloadProgress, ComposerInfo, ComposerDownloadProgress } from "@/types";

// Helper pour charger et trier les versions (DRY)
const loadVersions = async (checkUpdates = false) => {
  const versions = await listPhpVersions(checkUpdates);
  return versions.sort((a, b) => b.version.localeCompare(a.version));
};

interface PhpState {
  versions: PhpVersion[];
  composerInfo: ComposerInfo | null;
  isLoading: boolean;
  isRefreshing: boolean;
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  composerDownloadProgress: ComposerDownloadProgress | null;
  error: string | null;

  initialize: () => Promise<void>;
  reload: () => Promise<void>;
  refresh: () => Promise<void>;
  download: (version: string) => Promise<void>;
  update: (version: string) => Promise<void>;
  remove: (version: string) => void;
  setDefault: (version: string) => Promise<void>;
  setDownloadProgress: (progress: DownloadProgress) => void;
  completeDownload: () => Promise<void>;
  updateComposer: () => Promise<void>;
  setComposerDownloadProgress: (progress: ComposerDownloadProgress) => void;
  completeComposerDownload: () => Promise<void>;
}

export const usePhpStore = create<PhpState>()((set, get) => ({
  versions: [],
  composerInfo: null,
  isLoading: true,
  isRefreshing: false,
  isOperating: false,
  downloadProgress: null,
  composerDownloadProgress: null,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const [versions, composerInfo] = await Promise.all([
        loadVersions(),
        getComposerInfo(),
      ]);
      set({ versions, composerInfo, isLoading: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load PHP versions"));
      set({ isLoading: false, error: message });
    }
  },

  reload: async () => {
    try {
      const [versions, composerInfo] = await Promise.all([
        loadVersions(),
        getComposerInfo(),
      ]);
      set({ versions, composerInfo });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load PHP versions"));
      set({ error: message });
    }
  },

  refresh: async () => {
    try {
      set({ isRefreshing: true });
      const [versions, composerInfo] = await Promise.all([
        loadVersions(true),
        getComposerInfo(true),
      ]);
      set({ versions, composerInfo, isRefreshing: false });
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
      const message = getErrorMessage(error, i18n.t("Failed to download {{name}}", { name: `PHP ${version}` }));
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
      const message = getErrorMessage(error, i18n.t("Failed to update {{name}}", { name: `PHP ${version}` }));
      set({ isOperating: false, downloadProgress: null, error: message });
    }
  },

  remove: (version: string) => {
    // Optimistic update immédiat
    const versions = get().versions.map((v) =>
      v.version === version ? { ...v, is_installed: false } : v
    );
    set({ versions });

    // Fire and forget
    removePhpVersion(version);
  },

  setDefault: async (version: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await setDefaultPhpVersion(version);
      await get().reload();
      set({ isOperating: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to set {{name}} as default", { name: `PHP ${version}` }));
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

  updateComposer: async () => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await updateComposerApi();
      // Attendre l'event composer-download-complete
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to update {{name}}", { name: "Composer" }));
      set({ isOperating: false, composerDownloadProgress: null, error: message });
    }
  },

  setComposerDownloadProgress: (progress: ComposerDownloadProgress) => {
    set({ composerDownloadProgress: progress });
  },

  completeComposerDownload: async () => {
    set({ isOperating: false, composerDownloadProgress: null });
    await get().reload();
  },
}));
