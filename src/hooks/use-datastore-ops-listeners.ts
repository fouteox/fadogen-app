import { useEffect } from "react";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useDatastoreOpsStore } from "@/stores/datastore-operations";
import type { ServiceDownloadProgress } from "@/types";

export function useDatastoreOpsListeners(): void {
  useEffect(() => {
    const unlisteners: Promise<UnlistenFn>[] = [];

    unlisteners.push(
      listen<ServiceDownloadProgress>("service-download-progress", (e) => {
        useDatastoreOpsStore.setState({ downloadProgress: e.payload });
      }),
    );

    unlisteners.push(
      listen<string>("service-install-complete", (e) => {
        const serviceId = e.payload;
        useDatastoreOpsStore.setState((state) => {
          const operatingServices = new Set(state.operatingServices);
          operatingServices.delete(serviceId);
          return { operatingServices, downloadProgress: null };
        });
      }),
    );

    unlisteners.push(
      listen<string>("service-update-complete", (e) => {
        const serviceId = e.payload;
        useDatastoreOpsStore.setState((state) => {
          const operatingServices = new Set(state.operatingServices);
          operatingServices.delete(serviceId);
          return { operatingServices, downloadProgress: null };
        });
      }),
    );

    return () => {
      for (const p of unlisteners) {
        void p.then((unlisten) => unlisten());
      }
    };
  }, []);
}
