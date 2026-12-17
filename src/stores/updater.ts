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
let checkId = 0;

// Diagnostics and resource cleanup must not prevent a retry or a restart.
function bestEffort(operation: Promise<void>) {
  void operation.catch(() => {});
}

function releaseUpdate() {
  const update = pendingUpdate;
  pendingUpdate = null;
  if (update) bestEffort(update.close());
}

export const useUpdaterStore = create<UpdaterStoreState>()((set, get) => ({
  status: "idle",
  currentVersion: null,
  availableVersion: null,
  progress: null,
  failedStep: null,

  checkForUpdates: async () => {
    const { status } = get();
    if (status === "checking" || status === "downloading" || status === "installing") return;

    const id = ++checkId;
    releaseUpdate();
    set({ status: "checking", failedStep: null, availableVersion: null });

    try {
      const update = await check({ timeout: 30_000 });
      if (id !== checkId) {
        if (update) bestEffort(update.close());
        return;
      }

      if (!update) {
        set({ status: "up-to-date" });
        return;
      }

      bestEffort(info(`[Updater] Update available: ${update.version}`));
      pendingUpdate = update;
      set({
        status: "update-available",
        currentVersion: update.currentVersion,
        availableVersion: update.version,
      });
    } catch (err) {
      if (id !== checkId) return;
      // Plugin errors may contain local paths or signed URLs.
      const manifestError = "Could not fetch a valid release JSON from the remote";
      const reason = err instanceof Error ? err.message : err;
      bestEffort(
        logError(
          reason === manifestError
            ? `[Updater] ${manifestError}`
            : "[Updater] Failed to check for updates",
        ),
      );
      set({ status: "error", failedStep: "check" });
    }
  },

  startDownload: async () => {
    if (!pendingUpdate || get().status !== "update-available") return;

    const update = pendingUpdate;
    set({ status: "downloading", progress: { contentLength: null, downloaded: 0 } });

    try {
      let downloaded = 0;

      await update.download(
        (event) => {
          if (pendingUpdate !== update || get().status !== "downloading") return;
          if (event.event === "Started") {
            downloaded = 0;
            set({ progress: { contentLength: event.data.contentLength ?? null, downloaded: 0 } });
          } else if (event.event === "Progress") {
            downloaded += event.data.chunkLength;
            set((prev) => ({
              progress: { contentLength: prev.progress?.contentLength ?? null, downloaded },
            }));
          }
        },
        { timeout: 15 * 60_000 },
      );

      bestEffort(info("[Updater] Download complete"));
      set({ status: "ready-to-install", progress: null });
    } catch {
      releaseUpdate();
      bestEffort(logError("[Updater] Download failed"));
      set({ status: "error", failedStep: "download", progress: null });
    }
  },

  install: async () => {
    if (!pendingUpdate || get().status !== "ready-to-install") return;

    set({ status: "installing" });
    try {
      await pendingUpdate.install();
      releaseUpdate();
      bestEffort(info("[Updater] Update installed, relaunching"));
      await relaunch();
    } catch {
      releaseUpdate();
      bestEffort(logError("[Updater] Installation or restart failed"));
      set({ status: "error", failedStep: "install" });
    }
  },

  dismiss: () => {
    if (get().status === "downloading" || get().status === "installing") return;
    checkId++;
    releaseUpdate();
    set({
      status: "idle",
      availableVersion: null,
      progress: null,
      failedStep: null,
    });
  },
}));
