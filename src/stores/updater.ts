import { check, type Update } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { error as logError, info } from "@tauri-apps/plugin-log";
import { create } from "zustand";

type UpdaterStatus =
  | "idle"
  | "checking"
  | "up-to-date"
  | "update-available"
  | "downloading"
  | "installing"
  | "ready-to-install"
  | "error";

interface UpdaterProgress {
  contentLength: number | null;
  downloaded: number;
}

interface UpdaterStoreState {
  status: UpdaterStatus;
  currentVersion: string | null;
  availableVersion: string | null;
  progress: UpdaterProgress | null;
  failedStep: "check" | "download" | "install" | null;

  checkForUpdates: () => Promise<void>;
  startDownload: () => Promise<void>;
  install: () => Promise<void>;
  dismiss: () => void;
}

let pendingUpdate: Update | null = null;

export const useUpdaterStore = create<UpdaterStoreState>()((set, get) => ({
  status: "idle",
  currentVersion: null,
  availableVersion: null,
  progress: null,
  failedStep: null,

  checkForUpdates: async () => {
    const { status } = get();
    if (status === "checking" || status === "downloading" || status === "installing") return;

    set({ status: "checking", failedStep: null });

    try {
      const update = await check();

      if (!update) {
        set({ status: "up-to-date" });
        return;
      }

      await info(`[Updater] Update available: ${update.version}`);
      pendingUpdate = update;
      set({
        status: "update-available",
        currentVersion: update.currentVersion,
        availableVersion: update.version,
      });
    } catch (err) {
      await logError(`[Updater] Failed to check for updates: ${err}`);
      set({ status: "error", failedStep: "check" });
    }
  },

  startDownload: async () => {
    if (!pendingUpdate || get().status !== "update-available") return;

    set({ status: "downloading", progress: { contentLength: null, downloaded: 0 } });

    try {
      let downloaded = 0;

      await pendingUpdate.download((event) => {
        if (event.event === "Started") {
          set({ progress: { contentLength: event.data.contentLength ?? null, downloaded: 0 } });
        } else if (event.event === "Progress") {
          downloaded += event.data.chunkLength;
          set((prev) => ({
            progress: { contentLength: prev.progress?.contentLength ?? null, downloaded },
          }));
        }
      });

      await info("[Updater] Download complete");
      set({ status: "ready-to-install", progress: null });
    } catch (err) {
      await logError(`[Updater] Download failed: ${err}`);
      set({ status: "error", failedStep: "download", progress: null });
    }
  },

  install: async () => {
    if (!pendingUpdate || get().status !== "ready-to-install") return;

    set({ status: "installing" });
    try {
      await pendingUpdate.install();
      await info("[Updater] Update installed, relaunching");
      await relaunch();
    } catch (err) {
      await logError(`[Updater] Install failed: ${err}`);
      set({ status: "error", failedStep: "install" });
    }
  },

  dismiss: () => {
    if (pendingUpdate) {
      pendingUpdate.close();
      pendingUpdate = null;
    }
    set({
      status: "idle",
      availableVersion: null,
      progress: null,
      failedStep: null,
    });
  },
}));
