import { check } from "@tauri-apps/plugin-updater";
import { relaunch } from "@tauri-apps/plugin-process";
import { toast } from "sonner";
import i18n from "i18next";
import { error as logError, info } from "@tauri-apps/plugin-log";

export async function checkForUpdates(): Promise<void> {
  try {
    const update = await check();
    if (!update) return;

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
  } catch (err) {
    await logError(`[Updater] Failed to check for updates: ${err}`);
  }
}
