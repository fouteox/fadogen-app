import i18n from "i18next";
import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";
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
import {
  createRuntimeStoreSlice,
  setupRuntimeEventListeners,
  type RuntimeState,
  type RuntimeActions,
} from "./runtime-store";
import type { PhpVersion, ComposerInfo, ComposerDownloadProgress } from "@/types";

interface PhpState extends RuntimeState<PhpVersion, ComposerInfo>, RuntimeActions<string> {
  composerDownloadProgress: ComposerDownloadProgress | null;
  updateComposer: () => Promise<void>;
}

export const usePhpStore = create<PhpState>()((set, get) => {
  const baseSlice = createRuntimeStoreSlice<PhpVersion, ComposerInfo, string, PhpState>({
    resourceName: "PHP",
    versionIdKey: "version",
    sortVersions: (v) => v.sort((a, b) => b.version.localeCompare(a.version)),
    api: {
      listVersions: listPhpVersions,
      downloadVersion: downloadPhpVersion,
      updateVersion: updatePhpVersion,
      removeVersion: removePhpVersion,
      setDefaultVersion: setDefaultPhpVersion,
      getSecondaryInfo: getComposerInfo,
    },
    events: {
      progress: "php-download-progress",
      complete: "php-download-complete",
    },
  })(set, get);

  // Setup PHP event listeners (app-level, persist across navigation)
  setupRuntimeEventListeners(
    { progress: "php-download-progress", complete: "php-download-complete" },
    set,
    get,
  );

  // Setup Composer event listeners
  listen<ComposerDownloadProgress>("composer-download-progress", (event) => {
    set({ composerDownloadProgress: event.payload });
  });

  listen<string>("composer-download-complete", async () => {
    set({ isOperating: false, composerDownloadProgress: null });
    await get().reload();
  });

  return {
    ...baseSlice,
    composerDownloadProgress: null,

    updateComposer: async () => {
      if (get().isOperating) return;
      try {
        set({ isOperating: true, error: null });
        await updateComposerApi();
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to update {{name}}", { name: "Composer" }),
        );
        set({ isOperating: false, composerDownloadProgress: null, error: message });
      }
    },
  };
});
