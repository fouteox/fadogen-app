import i18n from "i18next";
import { create } from "zustand";
import {
  listNodeVersions,
  downloadNodeVersion,
  updateNodeVersion,
  removeNodeVersion,
  setDefaultNodeVersion,
  getBunInfo,
  installBun,
  removeBun,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { NodeVersion, DownloadProgress, BunInfo, BunDownloadProgress } from "@/types";

const loadVersions = async (checkUpdates = false) => {
  const versions = await listNodeVersions(checkUpdates);
  return versions.sort((a, b) => parseInt(b.major) - parseInt(a.major));
};

interface NodeState {
  versions: NodeVersion[];
  isLoading: boolean;
  isRefreshing: boolean;
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  error: string | null;

  // Bun state
  bunInfo: BunInfo | null;
  bunDownloadProgress: BunDownloadProgress | null;

  initialize: () => Promise<void>;
  reload: () => Promise<void>;
  refresh: () => Promise<void>;
  download: (major: string) => Promise<void>;
  update: (major: string) => Promise<void>;
  remove: (major: string) => void;
  setDefault: (major: string) => Promise<void>;
  setDownloadProgress: (progress: DownloadProgress) => void;
  completeDownload: () => Promise<void>;

  // Bun actions
  installBun: () => Promise<void>;
  removeBun: () => void;
  setBunDownloadProgress: (progress: BunDownloadProgress) => void;
  completeBunDownload: () => Promise<void>;
}

export const useNodeStore = create<NodeState>()((set, get) => ({
  versions: [],
  isLoading: true,
  isRefreshing: false,
  isOperating: false,
  downloadProgress: null,
  error: null,
  bunInfo: null,
  bunDownloadProgress: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const [versions, bunInfo] = await Promise.all([
        loadVersions(),
        getBunInfo(),
      ]);
      set({ versions, bunInfo, isLoading: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load {{resource}}", { resource: "Node.js" }));
      set({ isLoading: false, error: message });
    }
  },

  reload: async () => {
    try {
      const [versions, bunInfo] = await Promise.all([
        loadVersions(),
        getBunInfo(),
      ]);
      set({ versions, bunInfo });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load {{resource}}", { resource: "Node.js" }));
      set({ error: message });
    }
  },

  refresh: async () => {
    try {
      set({ isRefreshing: true });
      const [versions, bunInfo] = await Promise.all([
        loadVersions(true),
        getBunInfo(true),
      ]);
      set({ versions, bunInfo, isRefreshing: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to load {{resource}}", { resource: "Node.js" }));
      set({ error: message, isRefreshing: false });
    }
  },

  download: async (major: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await downloadNodeVersion(major);
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to download {{name}}", { name: `Node.js ${major}` }));
      set({ isOperating: false, downloadProgress: null, error: message });
    }
  },

  update: async (major: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await updateNodeVersion(major);
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to update {{name}}", { name: `Node.js ${major}` }));
      set({ isOperating: false, downloadProgress: null, error: message });
    }
  },

  remove: (major: string) => {
    const versions = get().versions.map((v) =>
      v.major === major ? { ...v, is_installed: false } : v
    );
    set({ versions });
    removeNodeVersion(major);
  },

  setDefault: async (major: string) => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await setDefaultNodeVersion(major);
      await get().reload();
      set({ isOperating: false });
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to set {{name}} as default", { name: `Node.js ${major}` }));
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

  // Bun actions
  installBun: async () => {
    if (get().isOperating) return;
    try {
      set({ isOperating: true, error: null });
      await installBun();
    } catch (error) {
      const message = getErrorMessage(error, i18n.t("Failed to install {{name}}", { name: "Bun" }));
      set({ isOperating: false, bunDownloadProgress: null, error: message });
    }
  },

  removeBun: () => {
    const bunInfo = get().bunInfo;
    if (bunInfo) {
      set({ bunInfo: { ...bunInfo, is_installed: false, version: "" } });
    }
    removeBun();
  },

  setBunDownloadProgress: (progress: BunDownloadProgress) => {
    set({ bunDownloadProgress: progress });
  },

  completeBunDownload: async () => {
    set({ isOperating: false, bunDownloadProgress: null });
    const bunInfo = await getBunInfo();
    set({ bunInfo });
  },
}));
