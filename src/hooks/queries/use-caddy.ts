import i18n from "i18next";
import { useState, useCallback } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { startCaddy, stopCaddy } from "@/lib/api";
import { caddyQueries } from "@/lib/queries/caddy";
import { caddyKeys } from "@/lib/query-keys";
import { getErrorMessage } from "@/lib/utils";
import { useLiveLogs } from "@/hooks/use-live-logs";
import type { CaddyStatus } from "@/types";

const EMPTY_LOGS: string[] = [];

export function useCaddy() {
  const queryClient = useQueryClient();
  const statusQuery = useQuery(caddyQueries.status());
  const logsQuery = useQuery(caddyQueries.logs());

  const [showLogs, setShowLogs] = useState(false);
  const { logs, addLog, clearLogs } = useLiveLogs(logsQuery.data ?? EMPTY_LOGS);

  const startMutation = useMutation({
    mutationFn: startCaddy,
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: caddyKeys.status() });
    },
  });

  const stopMutation = useMutation({
    mutationFn: stopCaddy,
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: caddyKeys.status() });
    },
  });

  const startupError = statusQuery.data?.startupError;
  const error = startupError
    ? getErrorMessage(startupError, i18n.t("An error occurred. Please try again."))
    : startMutation.error
      ? getErrorMessage(startMutation.error, i18n.t("Failed to start Caddy"))
      : stopMutation.error
        ? getErrorMessage(stopMutation.error, i18n.t("Failed to stop Caddy"))
        : null;

  const status: CaddyStatus | null = statusQuery.data?.status ?? null;
  const isOperating = startMutation.isPending || stopMutation.isPending;

  return {
    status,
    isOperating,
    error,
    logs,
    showLogs,
    toggleLogs: useCallback(() => setShowLogs((prev) => !prev), []),
    clearLogs,
    addLog,
    start: () => startMutation.mutate(),
    stop: () => stopMutation.mutate(),
  };
}
