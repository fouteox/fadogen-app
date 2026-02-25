import { useEffect } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { events } from "@/bindings";
import { useServiceOpsStore } from "@/stores/service-operations";
import { cleanupListeners } from "@/lib/tauri-utils";

export function useDatastoreOpsListeners(): void {
  useEffect(() => {
    const unlisteners: Promise<UnlistenFn>[] = [];

    unlisteners.push(
      events.serviceDownloadProgress.listen((e) => {
        const { serviceId, ...progress } = e.payload;
        useServiceOpsStore.getState().setDownloadProgress(serviceId, progress);
      }),
    );

    unlisteners.push(
      events.serviceInstallComplete.listen((e) => {
        useServiceOpsStore.getState().clearDownloadProgress(e.payload.serviceId);
      }),
    );

    unlisteners.push(
      events.serviceUpdateComplete.listen((e) => {
        useServiceOpsStore.getState().clearDownloadProgress(e.payload.serviceId);
      }),
    );

    return cleanupListeners(unlisteners);
  }, []);
}
