import { useEffect } from "react";
import type { UnlistenFn } from "@tauri-apps/api/event";
import type { QueryKey } from "@tanstack/react-query";
import { events } from "@/bindings";
import { queryClient } from "@/lib/query-client";
import {
  projectKeys,
  profileKeys,
  teamKeys,
  integrationKeys,
  serverKeys,
  datastoreKeys,
  caddyKeys,
  modeKeys,
  phpKeys,
  composerKeys,
  vpKeys,
  singletonServiceKeys,
  tunnelKeys,
} from "@/lib/query-keys";
import { isTransientStatus } from "@/lib/service-status";
import { cleanupListeners } from "@/lib/tauri-utils";
import { useServiceOpsStore } from "@/stores/service-operations";
import type { ServiceVersionInfo, TunnelState } from "@/types";

export function useTauriQueryBridge() {
  useEffect(() => {
    const unlisteners: Promise<UnlistenFn>[] = [];

    const invalidate =
      (...keys: QueryKey[]) =>
      () => {
        for (const queryKey of keys) {
          void queryClient.invalidateQueries({ queryKey });
        }
      };

    // Projects
    unlisteners.push(events.projectCreated.listen(invalidate(projectKeys.all)));
    unlisteners.push(events.projectDeleted.listen(invalidate(projectKeys.all)));
    unlisteners.push(events.projectUpdated.listen(invalidate(projectKeys.all)));

    // Teams & Blob
    unlisteners.push(
      events.teamBlobUpdated.listen(invalidate(teamKeys.all, integrationKeys.all, serverKeys.all)),
    );
    unlisteners.push(events.inviteJoinAccepted.listen(invalidate(teamKeys.all)));
    unlisteners.push(events.teamEvicted.listen(invalidate(teamKeys.all)));
    unlisteners.push(events.personalBlobUpdated.listen(invalidate(teamKeys.all, profileKeys.all)));

    // Mode — invalidate the precise status keys only. Using the `*.all` roots
    // would also drop the log queries living under them (caddy/singleton/traefik
    // logs), forcing a snapshot refetch that overlaps the live log stream.
    unlisteners.push(
      events.modeChanged.listen(
        invalidate(
          modeKeys.status(),
          caddyKeys.status(),
          datastoreKeys.databases(),
          datastoreKeys.caches(),
          singletonServiceKeys.reverb(),
          singletonServiceKeys.garage(),
          singletonServiceKeys.typesense(),
          singletonServiceKeys.mailpit(),
        ),
      ),
    );

    // Services ready
    unlisteners.push(events.servicesReady.listen(invalidate(caddyKeys.all)));

    // Datastore
    unlisteners.push(events.serviceInstallComplete.listen(invalidate(datastoreKeys.all)));
    unlisteners.push(events.serviceUpdateComplete.listen(invalidate(datastoreKeys.all)));
    unlisteners.push(
      events.serviceStatusChanged.listen(({ payload }) => {
        const { serviceId, status } = payload;
        if (isTransientStatus(status)) {
          // Direct cache update — service may not be in DB yet (install) or may be Stopped (update)
          for (const key of [datastoreKeys.databases(), datastoreKeys.caches()]) {
            queryClient.setQueryData<ServiceVersionInfo[]>(key, (old) =>
              old?.map((s) => (s.id === serviceId ? { ...s, status } : s)),
            );
          }
        } else {
          void queryClient.invalidateQueries({ queryKey: datastoreKeys.all });
        }
      }),
    );

    // Metadata loaded (PHP versions updated from remote)
    unlisteners.push(
      events.metadataLoaded.listen(
        invalidate(phpKeys.all, composerKeys.all, vpKeys.all, datastoreKeys.all),
      ),
    );

    // Download progress (all services — PHP, Composer, Singletons, Datastores)
    unlisteners.push(
      events.serviceDownloadProgress.listen(({ payload }) => {
        useServiceOpsStore.getState().setDownloadProgress(payload.serviceId, payload.progress);
      }),
    );

    // Install phases (PHP, Node, Composer, Garage, Reverb, Typesense, Datastores)
    unlisteners.push(
      events.serviceInstallPhase.listen(({ payload }) => {
        useServiceOpsStore.getState().setInstallPhase(payload.serviceId, payload.phase);
      }),
    );

    // Clear download progress and install phase on install/update complete
    unlisteners.push(
      events.serviceInstallComplete.listen(({ payload }) => {
        useServiceOpsStore.getState().clearDownloadProgress(payload.serviceId);
        useServiceOpsStore.getState().clearInstallPhase(payload.serviceId);
      }),
    );
    unlisteners.push(
      events.serviceUpdateComplete.listen(({ payload }) => {
        useServiceOpsStore.getState().clearDownloadProgress(payload.serviceId);
        useServiceOpsStore.getState().clearInstallPhase(payload.serviceId);
      }),
    );

    // Tunnel state: update query data directly from event payload
    unlisteners.push(
      events.tunnelState.listen((event) => {
        queryClient.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), (old) => ({
          ...old,
          [event.payload.projectId]: event.payload.state,
        }));
      }),
    );

    // Project generation state
    unlisteners.push(
      events.projectGenerationState.listen(({ payload }) => {
        useServiceOpsStore.getState().setProjectGenerating(payload.generating);
      }),
    );

    return cleanupListeners(unlisteners);
  }, []);
}
