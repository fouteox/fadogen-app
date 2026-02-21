import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useServiceOpsStore } from "@/stores/service-operations";
import { cleanupListeners } from "@/lib/tauri-utils";
import type { ServiceDownloadProgress } from "@/types";

export function useDatastoreOpsListeners(): void {
  useEffect(() => {
    const unlisteners: ReturnType<typeof listen>[] = [];

    unlisteners.push(
      listen<ServiceDownloadProgress>("service-download-progress", (e) => {
        const { serviceId, ...progress } = e.payload;
        useServiceOpsStore.getState().setDownloadProgress(serviceId, progress);
      }),
    );

    for (const event of ["service-install-complete", "service-update-complete"]) {
      unlisteners.push(
        listen<string>(event, (e) => {
          const store = useServiceOpsStore.getState();
          store.removeOperating(e.payload);
          store.clearDownloadProgress(e.payload);
        }),
      );
    }

    return cleanupListeners(unlisteners);
  }, []);
}
