import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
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
import {
  createRuntimeStoreSlice,
  setupRuntimeEventListeners,
  type RuntimeState,
  type RuntimeActions,
} from "./runtime-store";
import type { NodeVersion, BunInfo, BunDownloadProgress } from "@/types";

interface JsState extends RuntimeState<NodeVersion, BunInfo>, RuntimeActions<string> {
  bunDownloadProgress: BunDownloadProgress | null;
  installBun: () => Promise<void>;
  removeBun: () => void;
}

export const useJsStore = create<JsState>()((set, get) => {
  const baseSlice = createRuntimeStoreSlice<NodeVersion, BunInfo, string, JsState>({
    resourceName: "Node.js",
    versionIdKey: "major",
    sortVersions: (v) => v.sort((a, b) => parseInt(b.major) - parseInt(a.major)),
    api: {
      listVersions: listNodeVersions,
      downloadVersion: downloadNodeVersion,
      updateVersion: updateNodeVersion,
      removeVersion: removeNodeVersion,
      setDefaultVersion: setDefaultNodeVersion,
      getSecondaryInfo: getBunInfo,
    },
    events: {
      progress: "node-download-progress",
      complete: "node-download-complete",
    },
  })(set, get);

  // Setup Node.js event listeners (app-level, persist across navigation)
  setupRuntimeEventListeners(
    { progress: "node-download-progress", complete: "node-download-complete" },
    set,
    get,
  );

  // Setup Bun event listeners
  listen<BunDownloadProgress>("bun-download-progress", (event) => {
    set({ bunDownloadProgress: event.payload });
  });

  listen<string>("bun-download-complete", async () => {
    set({ isOperating: false, bunDownloadProgress: null });
    const bunInfo = await getBunInfo();
    set({ secondaryInfo: bunInfo });
  });

  return {
    ...baseSlice,
    bunDownloadProgress: null,

    installBun: async () => {
      if (get().isOperating) return;
      try {
        set({ isOperating: true, error: null });
        await installBun();
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to install {{name}}", { name: "Bun" }),
        );
        set({ isOperating: false, bunDownloadProgress: null, error: message });
      }
    },

    removeBun: () => {
      const bunInfo = get().secondaryInfo;
      if (bunInfo) {
        set({ secondaryInfo: { ...bunInfo, is_installed: false, version: "" } });
      }
      removeBun().catch((err) => error(`${err}`));
    },
  };
});
