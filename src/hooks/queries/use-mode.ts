import i18n from "i18next";
import { useState, useCallback } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { switchDevMode } from "@/lib/api";
import { modeQueries } from "@/lib/queries/mode";
import { modeKeys } from "@/lib/query-keys";
import { getErrorMessage } from "@/lib/utils";
import { useLiveLogs } from "@/hooks/use-live-logs";
import { MODE_STATUS_REFETCH_INTERVAL } from "@/lib/constants";
import { DEV_MODE, type DevMode, type ModeStatus } from "@/types";

const EMPTY_LOGS: string[] = [];

/**
 * Lightweight hook for components that only need isDockerMode.
 */
export function useModeStatus(): ModeStatus | null {
  const { data } = useQuery(modeQueries.status());
  return data ?? null;
}

/**
 * Full hook for the dashboard page (switching, traefik logs).
 */
export function useMode() {
  const queryClient = useQueryClient();
  const statusQuery = useQuery({
    ...modeQueries.status(),
    refetchInterval: MODE_STATUS_REFETCH_INTERVAL,
  });

  const [validationError, setValidationError] = useState<string | null>(null);
  const [showTraefikLogs, setShowTraefikLogs] = useState(false);

  const switchMutation = useMutation({
    mutationFn: switchDevMode,
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: modeKeys.all });
    },
  });

  const logsQuery = useQuery({
    ...modeQueries.traefikLogs(),
    enabled:
      statusQuery.data?.currentMode === DEV_MODE.DOCKER &&
      statusQuery.data?.traefikRunning === true,
  });

  const {
    logs: traefikLogs,
    addLog: addTraefikLog,
    clearLogs: clearTraefikLogs,
  } = useLiveLogs(logsQuery.data ?? EMPTY_LOGS);

  const switchMode = (mode: DevMode) => {
    const status = statusQuery.data;
    if (status?.currentMode === mode) return;

    setValidationError(null);
    switchMutation.reset();

    if (mode === DEV_MODE.DOCKER) {
      if (!status?.dockerRunning) {
        setValidationError(i18n.t("Docker daemon is not running"));
        return;
      }
      if (!status?.composeAvailable) {
        setValidationError(i18n.t("Docker Compose is not available"));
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
    traefikLogs,
    showTraefikLogs,
    toggleTraefikLogs: useCallback(() => setShowTraefikLogs((prev) => !prev), []),
    addTraefikLog,
    clearTraefikLogs,
    switchMode,
  };
}
