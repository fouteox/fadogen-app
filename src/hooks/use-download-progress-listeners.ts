import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useServiceOpsStore, type DownloadProgress } from "@/stores/service-operations";
import { cleanupListeners } from "@/lib/tauri-utils";

export function useDownloadProgressListeners(): void {
  useEffect(() => {
    const unlisteners: ReturnType<typeof listen>[] = [];

    const progressEvents: [string, string][] = [
      ["php-download-progress", "php"],
      ["composer-download-progress", "composer"],
      ["node-download-progress", "node"],
      ["bun-download-progress", "bun"],
    ];

    for (const [event, id] of progressEvents) {
      unlisteners.push(
        listen<DownloadProgress>(event, (e) => {
          useServiceOpsStore.getState().setDownloadProgress(id, e.payload);
        }),
      );
    }

    // Complete events: clear the operating flag for the group (php/js) and
    // the download progress for the specific tool.
    const completeEvents: [string, string, string][] = [
      ["php-download-complete", "php", "php"],
      ["composer-download-complete", "php", "composer"],
      ["node-download-complete", "js", "node"],
      ["bun-download-complete", "js", "bun"],
    ];

    for (const [event, operatingId, progressId] of completeEvents) {
      unlisteners.push(
        listen(event, () => {
          const s = useServiceOpsStore.getState();
          s.removeOperating(operatingId);
          s.clearDownloadProgress(progressId);
        }),
      );
    }

    return cleanupListeners(unlisteners);
  }, []);
}
