import i18n from "i18next";
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { modeQueries } from "@/lib/queries/mode";
import { modeKeys } from "@/lib/query-keys";
import { getErrorMessage } from "@/lib/utils";
import { containerModeUnavailableReason } from "@/lib/podman";
import { MODE_STATUS_REFETCH_INTERVAL } from "@/lib/constants";
import { DEV_MODE, type DevMode, type ModeStatus } from "@/types";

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
 * Full hook for the dashboard page (mode switching).
 */
export function useMode() {
  const queryClient = useQueryClient();
  const statusQuery = useQuery({
    ...modeQueries.status(),
    refetchInterval: MODE_STATUS_REFETCH_INTERVAL,
  });

  const [validationError, setValidationError] = useState<string | null>(null);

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

    switchMutation.mutate(mode);
  };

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
  };
}
