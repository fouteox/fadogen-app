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
import { MODE_STATUS_REFETCH_INTERVAL } from "@/lib/constants";
import { DEV_MODE, type DevMode, type MachineState, type ModeStatus } from "@/types";

/**
 * Lightweight hook for components that only need the mode status.
 */
export function useModeStatus(): ModeStatus | null {
  const { data } = useQuery(modeQueries.status());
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
  });

  const switchMode = (mode: DevMode) => {
    const status = statusQuery.data;
    if (status?.currentMode === mode) return;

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
      : null);

  return {
    status: statusQuery.data ?? null,
    isSwitching: switchMutation.isPending,
    error,
    switchMode,
    dataNoticePending,
    confirmDataNotice,
    cancelDataNotice,
  };
}
