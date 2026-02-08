import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { toast } from "sonner";
import i18n from "i18next";
import { error as logError, info } from "@tauri-apps/plugin-log";

export type ManualUpdateResult =
  | { status: "up-to-date" }
  | { status: "update-available"; version: string }
  | { status: "error"; error: unknown };

async function performUpdateCheck(): Promise<ManualUpdateResult> {
  try {
    const update = await check();
    if (!update) return { status: "up-to-date" };

    await info(`[Updater] Update available: ${update.version}`);
    await update.downloadAndInstall();
    await info("[Updater] Update downloaded and installed");

    toast.success(i18n.t("Update ready — version {{version}}", { version: update.version }), {
      duration: Infinity,
      action: {
        label: i18n.t("Restart"),
        onClick: () => relaunch(),
      },
    });

    return { status: "update-available", version: update.version };
  } catch (err) {
    await logError(`[Updater] Failed to check for updates: ${err}`);
    return { status: "error", error: err };
  }
}

export async function checkForUpdates(): Promise<void> {
  await performUpdateCheck();
}

export async function checkForUpdatesManual(): Promise<ManualUpdateResult> {
  return performUpdateCheck();
}
