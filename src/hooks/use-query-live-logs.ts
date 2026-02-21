import { useCallback } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useLiveLogs } from "@/hooks/use-live-logs";
import { useTauriEvent } from "@/hooks/use-tauri-events";

const EMPTY_LOGS: string[] = [];

interface UseQueryLiveLogsOptions {
  queryKey: readonly unknown[];
  queryFn: () => Promise<string[]>;
  eventChannel: string;
  clearFn?: () => Promise<unknown>;
  enabled?: boolean;
}

export function useQueryLiveLogs({
  queryKey,
  queryFn,
  eventChannel,
  clearFn,
  enabled = true,
}: UseQueryLiveLogsOptions) {
  const queryClient = useQueryClient();
  const logsQuery = useQuery({ queryKey, queryFn, enabled });
  const { logs, addLog, clearLogs: clearLiveLogs } = useLiveLogs(logsQuery.data ?? EMPTY_LOGS);

  useTauriEvent<string>(eventChannel, addLog);

  const clearLogs = useCallback(async () => {
    if (clearFn) await clearFn();
    clearLiveLogs();
    queryClient.setQueryData(queryKey, []);
  }, [clearFn, clearLiveLogs, queryClient, queryKey]);

  return { logs, clearLogs };
}
