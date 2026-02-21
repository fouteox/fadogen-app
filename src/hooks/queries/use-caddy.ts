import i18n from "i18next";
import { useState, useCallback } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { caddyQueries } from "@/lib/queries/caddy";
import { caddyKeys } from "@/lib/query-keys";
import { getErrorMessage } from "@/lib/utils";
import { useQueryLiveLogs } from "@/hooks/use-query-live-logs";
import type { CaddyStatus } from "@/types";

export function useCaddy() {
  const queryClient = useQueryClient();
  const statusQuery = useQuery(caddyQueries.status());

  const [showLogs, setShowLogs] = useState(false);
  const { logs, clearLogs } = useQueryLiveLogs({
    queryKey: caddyKeys.logs(),
    queryFn: api.getCaddyLogs,
    eventChannel: "caddy:log",
  });

  const startMutation = useMutation({
    mutationFn: api.startCaddy,
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: caddyKeys.status() });
    },
  });

  const stopMutation = useMutation({
    mutationFn: api.stopCaddy,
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
    start: () => startMutation.mutate(),
    stop: () => stopMutation.mutate(),
  };
}
