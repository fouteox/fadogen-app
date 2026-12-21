import { useEffect } from "react";
import i18n from "i18next";
import { toast } from "sonner";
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
  singletonServiceKeys,
  modeKeys,
  phpKeys,
  composerKeys,
  vpKeys,
  tunnelKeys,
} from "@/lib/query-keys";
import { isTransientStatus } from "@/lib/service-status";
import { patchServiceInDatastoreCache } from "@/lib/datastore-cache";
import { cleanupListeners } from "@/lib/tauri-utils";
import { invalidateAfterEvent } from "@/lib/invalidate-after-event";
import { useServiceOpsStore } from "@/stores/service-operations";
import { useProvisioningStore } from "@/stores/provisioning";
import { useImagePullStore } from "@/stores/image-pull";
import { useDataCopyStore } from "@/stores/data-copy";
import type { ServiceVersionInfo, TunnelState } from "@/types";

/**
 * Whether a datastore install is mid-flight. While true, refetching the
 * databases/caches lists would drop the optimistic install placeholder (a
 * REQUESTED row not yet persisted in the DB) before its own events resolve.
 */
function hasInFlightDatastoreInstall(): boolean {
  if (useServiceOpsStore.getState().operatingServices.size > 0) return true;
  for (const key of [datastoreKeys.databases(), datastoreKeys.caches()]) {
    const services = queryClient.getQueryData<ServiceVersionInfo[]>(key);
    if (services?.some((s) => isTransientStatus(s.status))) return true;
  }
  return false;
}

export function useTauriQueryBridge() {
  useEffect(() => {
    const unlisteners: Promise<UnlistenFn>[] = [];

    // Every invalidation the bridge makes on an event goes through
    // `invalidateAfterEvent`, so a read in flight never absorbs it.
    const invalidate =
      (...keys: QueryKey[]) =>
      () => {
        for (const queryKey of keys) {
          invalidateAfterEvent(queryClient, queryKey);
        }
      };

    // Projects
    unlisteners.push(events.projectCreated.listen(invalidate(projectKeys.all)));
    // Deletion also drops the per-project switch cache: the mode query has
    // no polling, and a deleted project's page would keep showing its
    // deposited state until a remount (review of PR #63).
    unlisteners.push(
      events.projectDeleted.listen(invalidate(projectKeys.all, modeKeys.projectContainerStates())),
    );
    unlisteners.push(events.projectUpdated.listen(invalidate(projectKeys.all)));

    // Teams & Blob
    unlisteners.push(
      events.teamBlobUpdated.listen(invalidate(teamKeys.all, integrationKeys.all, serverKeys.all)),
    );
    unlisteners.push(events.inviteJoinAccepted.listen(invalidate(teamKeys.all)));
    unlisteners.push(events.teamEvicted.listen(invalidate(teamKeys.all)));
    unlisteners.push(events.personalBlobUpdated.listen(invalidate(teamKeys.all, profileKeys.all)));

    // Machine transitions during a reconciliation (a project gesture or the
    // startup one): the status carries the observed Machine state, refresh
    // it at each step.
    unlisteners.push(events.modeMachineStateChanged.listen(invalidate(modeKeys.status())));

    // Pinned-image pre-pull progress (a project gesture and the startup
    // reconciliation, ADR 0015). Bridged here at the app root so a pull
    // already in flight when the dashboard mounts still shows its progress;
    // the backend closes every batch, on failure too, so the store never
    // keeps a stale entry.
    unlisteners.push(
      events.modeImagePullProgress.listen(({ payload }) => {
        useImagePullStore.getState().setProgress(payload);
      }),
    );
    // The data a project carries across its switch (ADR 0025): the phase
    // shows on that project's page, and the closing event fires whatever
    // the outcome, so a failed copy leaves no phase behind.
    unlisteners.push(
      events.modeDataCopyProgress.listen(({ payload }) => {
        useDataCopyStore.getState().setPhase(payload.projectId, payload.phase);
      }),
    );
    unlisteners.push(
      events.modeDataCopyComplete.listen(({ payload }) => {
        useDataCopyStore.getState().clearProject(payload.projectId);
        // A switch that carried nothing is not a failure, and nothing else
        // would say it: the rows stayed on the side the project just left.
        // A copy that failed says so through the gesture's own error.
        if (payload.outcome === "skipped") {
          toast.info(
            i18n.t("This switch carried no data: the project's rows stayed where they were."),
          );
        }
      }),
    );
    unlisteners.push(
      events.modeImagePullComplete.listen(({ payload }) => {
        // Only the displayed batch's completion clears the spinner: an
        // overlapping batch may still be downloading.
        useImagePullStore.getState().clearBatch(payload.batch);
        // A closed batch may have recorded (or cleared) a startup pre-pull
        // error in the mode status: refresh it now rather than leaving a
        // success-looking interval until the next poll. The startup rollout
        // settles behind this same event and can have first-deposited a
        // copy-less born-on project: the cached per-project switch states
        // must refetch too, or a page mounted during the rollout keeps
        // showing OFF over an ON copy until a remount.
        invalidateAfterEvent(queryClient, modeKeys.status());
        invalidateAfterEvent(queryClient, modeKeys.projectContainerStates());
      }),
    );

    // Services ready
    unlisteners.push(
      events.servicesReady.listen(invalidate(caddyKeys.all, singletonServiceKeys.mailpit())),
    );

    // Datastore
    unlisteners.push(events.serviceInstallComplete.listen(invalidate(datastoreKeys.all)));
    unlisteners.push(events.serviceUpdateComplete.listen(invalidate(datastoreKeys.all)));
    unlisteners.push(
      events.serviceStatusChanged.listen(({ payload }) => {
        const { serviceId, status } = payload;
        if (isTransientStatus(status)) {
          // Direct cache update, service may not be in DB yet (install) or may be Stopped (update)
          patchServiceInDatastoreCache(queryClient, serviceId, (s) => ({ ...s, status }));
        } else {
          // Only the service lists carry per-service status; refetch just those
          // instead of the whole datastore tree (which would also drop the
          // available-services and startup-errors queries).
          invalidateAfterEvent(queryClient, datastoreKeys.databases());
          invalidateAfterEvent(queryClient, datastoreKeys.caches());
        }
      }),
    );

    // vp installed a version, or lost one, whoever asked for it: the app, a
    // terminal, or a shim resolving a version on first use.
    unlisteners.push(events.vpEnvChanged.listen(invalidate(vpKeys.envList())));

    // Metadata loaded (PHP versions updated from remote). The datastore lists
    // only need refreshing for their update-available flags, so scope the
    // invalidation to the service lists and skip it entirely while an install
    // is in flight, refetching would drop the optimistic install placeholder
    // before its own status events resolve.
    unlisteners.push(
      events.metadataLoaded.listen(() => {
        invalidateAfterEvent(queryClient, phpKeys.all);
        invalidateAfterEvent(queryClient, composerKeys.all);
        invalidateAfterEvent(queryClient, vpKeys.all);
        if (!hasInFlightDatastoreInstall()) {
          invalidateAfterEvent(queryClient, datastoreKeys.databases());
          invalidateAfterEvent(queryClient, datastoreKeys.caches());
        }
      }),
    );

    // Download progress (all services, PHP, Composer, Singletons, Datastores)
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

    // Server provisioning progress & logs. Buffered globally (not per page) so a
    // run started on the server's dedicated page keeps streaming into the store
    // while the user is elsewhere, and the logs are intact when they return.
    unlisteners.push(
      events.provisioningProgress.listen(({ payload }) => {
        useProvisioningStore.getState().setProgress(payload.serverId, payload.progress);
      }),
    );
    unlisteners.push(
      events.provisioningLog.listen(({ payload }) => {
        useProvisioningStore.getState().appendLog(payload.serverId, payload.line);
      }),
    );

    return cleanupListeners(unlisteners);
  }, []);
}
