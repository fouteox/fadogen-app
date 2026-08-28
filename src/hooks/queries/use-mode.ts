import i18n from "i18next";
import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { events } from "@/bindings";
import { modeQueries } from "@/lib/queries/mode";
import { settingsQueries } from "@/lib/queries/settings";
import { useUpdateSettings } from "@/hooks/queries/use-settings";
import { modeKeys } from "@/lib/query-keys";
import { cleanupListeners } from "@/lib/tauri-utils";
import { getErrorMessage } from "@/lib/utils";
import { containerModeUnavailableReason, isTransientMachineState } from "@/lib/podman";
import { mergeDisplayedProgress, useImagePullStore } from "@/stores/image-pull";
import { MODE_STATUS_REFETCH_INTERVAL } from "@/lib/constants";
import {
  DEV_MODE,
  type DevMode,
  type ImagePullProgress,
  type MachineState,
  type ModeStatus,
} from "@/types";

/**
 * Lightweight hook for components that only need the mode status.
 */
export function useModeStatus(): ModeStatus | null {
  const { data } = useQuery(modeQueries.status());
  return data ?? null;
}

/**
 * Mode status polled while the component stays mounted: a surface showing
 * observed unit state outside the dashboard (the project page's pod
 * indicator) needs its own polling — no event is emitted when a pod dies,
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
 * Returns true when the app is in Container mode.
 */
export function useIsContainerMode(): boolean {
  const status = useModeStatus();
  return status?.currentMode === DEV_MODE.CONTAINER;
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
 * Live progress of the pinned-image pre-pull a switch or the startup
 * reconciliation drives (ADR 0015), or null outside a pull batch. The
 * events are bridged into the store at the app root (use-tauri-query-bridge),
 * so a pull already in flight when this component mounts still shows; the
 * backend closes every batch — on failure too — so the display never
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

/**
 * The per-project container switch (ADR 0017): the desired state read from
 * the deposited pod file, and the gesture that flips it. The observed pod
 * state comes from the polled mode status instead (`useModeStatus`).
 */
export function useProjectContainerState(projectId: string) {
  const queryClient = useQueryClient();
  const stateQuery = useQuery(modeQueries.projectContainerState(projectId));
  const mutation = useMutation({
    mutationFn: (enabled: boolean) => api.setProjectContainerState(projectId, enabled),
    // Even a failed gesture can have moved state (a deposit that landed
    // before its start failed): refetch the desired state and the observed
    // units either way.
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
    },
  });
  return { stateQuery, mutation };
}

/**
 * Full hook for the dashboard page (mode switching).
 */
export function useMode() {
  const queryClient = useQueryClient();
  const statusQuery = useQuery({
    ...modeQueries.status(),
    refetchInterval: MODE_STATUS_REFETCH_INTERVAL,
  });

  const [validationError, setValidationError] = useState<string | null>(null);
  // The first switch to Container mode waits behind the data notice
  // (ADR 0016): each mode owns its services' data, the switch only promises
  // the runtime. The acknowledgement is persisted in settings.
  const [dataNoticePending, setDataNoticePending] = useState(false);
  const { data: settings } = useQuery(settingsQueries.get());
  const updateSettings = useUpdateSettings();

  const switchMutation = useMutation({
    mutationFn: api.switchDevMode,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
    },
    // A failed switch can still have changed the status: a same-mode retry
    // whose pre-pull found every image present clears the stored startup
    // error without emitting any event (the no-pull fast path), and a
    // later failure ends the mutation here — the cached status would keep
    // showing the obsolete error until the next poll.
    onError: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.status() });
    },
  });

  // A startup image pre-pull failure means the release reconciliation was
  // skipped and the pods may run outdated images: the deferred startup has
  // no caller, so the polled status carries the error to the banner. A
  // successful pre-pull (next launch, a completed switch, or the same-mode
  // retry below) clears it.
  const startupReconciliationError = statusQuery.data?.startupReconciliationError
    ? getErrorMessage(
        statusQuery.data.startupReconciliationError,
        i18n.t("An error occurred. Please try again."),
      )
    : null;

  const switchMode = (mode: DevMode) => {
    // A switch, or the notice acknowledgement that precedes one, is still
    // in flight: a second gesture would race a concurrent switch_dev_mode
    // against the first (the acknowledgement window closes the dialog and
    // optimistically satisfies the notice check below). The toggle is
    // disabled through isSwitching for the same window; this guard is the
    // defensive twin.
    if (switchMutation.isPending || updateSettings.isPending) return;

    const status = statusQuery.data;
    // A failed startup reconciliation OR a failed switch mutation leaves
    // work pending: selecting Container again retries it — the backend
    // supports the same-mode retry and preserves the running deployment on
    // failure. A retry can clear the startup error (successful pre-pull)
    // and then fail later, so the mutation error keeps the gesture
    // enabled. Any other same-mode gesture stays a no-op.
    const retryingContainer =
      mode === DEV_MODE.CONTAINER &&
      (startupReconciliationError !== null || switchMutation.isError);
    // A Native switch can fail AFTER persisting the mode (a reachable
    // Machine refusing a Unit stop): the refreshed status already shows
    // Native, and without this retry the failed container workload would
    // keep running with no direct path to stop it (review of PR #63).
    const retryingNative =
      mode === DEV_MODE.NATIVE && (startupReconciliationError !== null || switchMutation.isError);
    if (status?.currentMode === mode && !retryingContainer && !retryingNative) return;

    setValidationError(null);
    switchMutation.reset();

    if (mode === DEV_MODE.CONTAINER && status) {
      const reason = containerModeUnavailableReason(i18n.t, status.podman);
      if (reason) {
        setValidationError(reason);
        return;
      }
    }

    if (mode === DEV_MODE.CONTAINER && settings?.modeDataNoticeAcknowledged !== true) {
      setDataNoticePending(true);
      return;
    }

    switchMutation.mutate(mode);
  };

  const confirmDataNotice = async () => {
    setDataNoticePending(false);
    // The acknowledgement must land before the switch: update_settings
    // rewrites every settings column from a read-merge, dev_mode included,
    // so a concurrent write could restore the pre-switch mode. And if the
    // acknowledgement cannot be persisted, switching anyway would skip the
    // one-time notice forever after.
    try {
      await updateSettings.mutateAsync({ modeDataNoticeAcknowledged: true });
    } catch (error) {
      setValidationError(getErrorMessage(error, i18n.t("Failed to switch mode")));
      return;
    }
    switchMutation.mutate(DEV_MODE.CONTAINER);
  };

  const cancelDataNotice = () => setDataNoticePending(false);

  const error =
    validationError ??
    (switchMutation.error
      ? getErrorMessage(switchMutation.error, i18n.t("Failed to switch mode"))
      : null) ??
    startupReconciliationError;

  return {
    status: statusQuery.data ?? null,
    // The acknowledgement persistence belongs to the switching window: the
    // controls stay disabled until the switch it precedes has been
    // launched.
    isSwitching: switchMutation.isPending || updateSettings.isPending,
    error,
    switchMode,
    dataNoticePending,
    confirmDataNotice,
    cancelDataNotice,
  };
}
