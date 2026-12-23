import i18n from "i18next";
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { events, type NativeBuilds } from "@/bindings";
import { modeQueries } from "@/lib/queries/mode";
import { caddyKeys, modeKeys, phpKeys, projectKeys } from "@/lib/query-keys";
import { cleanupListeners } from "@/lib/tauri-utils";
import { getErrorMessage } from "@/lib/utils";
import { isTransientMachineState } from "@/lib/podman";
import { useDataCopyStore } from "@/stores/data-copy";
import { mergeDisplayedProgress, useImagePullStore } from "@/stores/image-pull";
import { MODE_STATUS_REFETCH_INTERVAL } from "@/lib/constants";
import type { DevMode, ImagePullProgress, MachineState, ModeStatus } from "@/types";

/**
 * Lightweight hook for components that only need the mode status.
 */
export function useModeStatus(): ModeStatus | null {
  const { data } = useQuery(modeQueries.status());
  return data ?? null;
}

/**
 * The native builds this platform serves, `undefined` while they are being
 * read and when the read failed: a creation form then warns of nothing.
 */
export function useNativeBuilds(): NativeBuilds | undefined {
  return useQuery(modeQueries.nativeBuilds()).data;
}

/**
 * Mode status polled while the component stays mounted: a surface showing
 * observed unit state outside the dashboard (the project page's pod
 * indicator) needs its own polling, no event is emitted when a pod dies,
 * restarts or is driven from inside the Machine, only the poll sees it.
 */
export function usePolledModeStatus(): ModeStatus | null {
  const { data } = useQuery({
    ...modeQueries.status(),
    refetchInterval: MODE_STATUS_REFETCH_INTERVAL,
  });
  return data ?? null;
}

/**
 * Transient Machine phase driven by the reconciliation events (creating,
 * starting), or null when the polled status is authoritative. A creation can
 * run for minutes while `podman machine list` still reports the Machine as
 * absent, so the event phase wins over the polled state until a steady state
 * lands (the backend emits one even on failure).
 */
export function useMachinePhase(): MachineState | null {
  const [phase, setPhase] = useState<MachineState | null>(null);

  useEffect(() => {
    const unlisten = events.modeMachineStateChanged.listen((event) => {
      const { state } = event.payload;
      setPhase(isTransientMachineState(state) ? state : null);
    });
    return cleanupListeners([unlisten]);
  }, []);

  return phase;
}

/**
 * Live progress of the pinned-image pre-pull a project gesture or the
 * startup reconciliation drives (ADR 0015), or null outside a pull batch. The
 * events are bridged into the store at the app root (use-tauri-query-bridge),
 * so a pull already in flight when this component mounts still shows; the
 * backend closes every batch, on failure too, so the display never
 * outlives the pull.
 */
export function useImagePullProgress(): ImagePullProgress | null {
  const batches = useImagePullStore((state) => state.batches);
  const closed = useImagePullStore((state) => state.closed);
  const { data } = useQuery(modeQueries.status());
  // Merged per batch, never a global authority: a pull that emitted before
  // the app-root listeners mounted only exists in the polled backend
  // mirror, and must stay visible while unrelated batches live and
  // complete in the event stream.
  return mergeDisplayedProgress({ batches, closed }, data?.imagePullProgress ?? null);
}

/** What the project's page asks of a pod: `copy` and `keep` answer the data it is still owed. */
export type PodGesture = "switchOn" | "switchOff" | "copy" | "keep";

const POD_GESTURES: Record<PodGesture, (projectId: string) => Promise<unknown>> = {
  switchOn: (projectId) => api.setProjectContainerState(projectId, true),
  switchOff: (projectId) => api.setProjectContainerState(projectId, false),
  copy: api.copyProjectDataIntoPod,
  keep: api.keepProjectPodData,
};

/**
 * The per-project container switch (ADR 0017): the desired state read from
 * the deposited pod file, and the gestures that act on it. The observed pod
 * state comes from the polled mode status instead (`useModeStatus`).
 */
export function useProjectContainerState(projectId: string) {
  const queryClient = useQueryClient();
  const stateQuery = useQuery({
    ...modeQueries.projectContainerState(projectId),
    refetchInterval: (query) => {
      const ready = query.state.data?.applicationReady;
      if (ready == null) return false;
      return ready ? MODE_STATUS_REFETCH_INTERVAL : 5_000;
    },
  });
  // Stopping a local pod needs no network. A start may have to pull images,
  // in which case Tauri reports the failure and the user can retry.
  const mutation = useMutation({
    networkMode: "always",
    mutationFn: (gesture: PodGesture) => POD_GESTURES[gesture](projectId),
    // Even a failed gesture can have moved state (a deposit that landed
    // before its start failed): refetch the desired state and the observed
    // units either way.
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
    },
  });
  // A copy outlives the page that asked for it, and a launch runs its own:
  // a gesture on the pod waits until the data has settled.
  const copying = useDataCopyStore((state) => state.phases[projectId] !== undefined);
  return { stateQuery, mutation, busy: mutation.isPending || copying };
}

/**
 * The per-project mode gesture (ADR 0025): moving a project between Native,
 * Container switched off and Container switched on. Moving INTO the
 * Container mode switches its pod on; the interrupteur above turns it off
 * again without leaving the mode.
 */
export function useProjectMode(projectId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    networkMode: "always",
    // `planAccepted` carries the developer's validation of the plan the
    // Native direction needs: the backend refuses that direction without it
    // whenever the plan has something to say (ADR 0025).
    mutationFn: ({ mode, planAccepted = false }: { mode: DevMode; planAccepted?: boolean }) =>
      api.setProjectMode(projectId, mode, planAccepted),
    // Even a failed gesture can have moved state (the mode committed before
    // a start failed): refetch the project, the desired state and the
    // observed units either way. The plan of the way back can install the
    // project's PHP version before anything else fails, and no event
    // refetches the PHP versions on its own.
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
      queryClient.invalidateQueries({ queryKey: projectKeys.all });
      queryClient.invalidateQueries({ queryKey: caddyKeys.status() });
      queryClient.invalidateQueries({ queryKey: phpKeys.all });
    },
  });
}

/**
 * The "Reconcile the containers" action: it replays the launch
 * reconciliation and consumes the two durable Machine tokens when it
 * settles without a failure (ADR 0025). It replaces the global switch,
 * which was the only gesture that cleared them.
 */
export function useReconcileContainers() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => api.reconcileContainers(),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
    },
  });
}

/**
 * The dashboard's view of the local container stack: the polled status, the
 * pending reconciliation the banner names, and the action that replays it.
 */
export function useContainerStack() {
  const statusQuery = useQuery({
    ...modeQueries.status(),
    refetchInterval: MODE_STATUS_REFETCH_INTERVAL,
  });
  const reconcile = useReconcileContainers();

  // A startup image pre-pull failure means the release reconciliation was
  // skipped and the pods may run outdated images: the deferred startup has
  // no caller, so the polled status carries the error to the banner. A
  // successful reconciliation (the next launch, or the action below) clears
  // it.
  const startupReconciliationError = statusQuery.data?.startupReconciliationError
    ? getErrorMessage(
        statusQuery.data.startupReconciliationError,
        i18n.t("An error occurred. Please try again."),
      )
    : null;

  const error =
    (reconcile.error
      ? getErrorMessage(reconcile.error, i18n.t("Failed to reconcile the containers"))
      : null) ?? startupReconciliationError;

  return {
    status: statusQuery.data ?? null,
    error,
    reconcile: () => reconcile.mutate(),
    isReconciling: reconcile.isPending,
  };
}
