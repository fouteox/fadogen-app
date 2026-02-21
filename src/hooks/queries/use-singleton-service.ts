import { useState, useCallback } from "react";
import i18n from "i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { getErrorMessage } from "@/lib/utils";
import { getFirstMutationError } from "@/lib/mutation-utils";

interface DownloadProgress {
  bytesDownloaded: number;
  totalBytes: number;
  percentage: number;
}

export interface SingletonServiceConfig<TStatus> {
  queryKey: readonly string[];
  getStatus: () => Promise<TStatus>;
  install: (port: number, autoStart: boolean) => Promise<TStatus>;
  remove: () => Promise<void>;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  updateConfig: (port: number, autoStart: boolean) => Promise<void>;
  update: () => Promise<TStatus>;
  downloadEventChannel: string;
}

interface MutationCallbacks {
  onSuccess?: () => void;
  onError?: (error: Error) => void;
  onSettled?: () => void;
}

export function useSingletonService<TStatus>(config: SingletonServiceConfig<TStatus>) {
  const queryClient = useQueryClient();
  const statusQuery = useQuery({ queryKey: config.queryKey, queryFn: config.getStatus });
  const [downloadProgress, setDownloadProgress] = useState<DownloadProgress | null>(null);

  const handleDownloadProgress = useCallback((payload: DownloadProgress) => {
    setDownloadProgress(payload);
  }, []);
  useTauriEvent(config.downloadEventChannel, handleDownloadProgress);

  const installMutation = useMutation({
    mutationFn: ({ port, autoStart }: { port: number; autoStart: boolean }) =>
      config.install(port, autoStart),
    onSuccess: (data) => {
      queryClient.setQueryData(config.queryKey, data);
    },
    onSettled: () => {
      setDownloadProgress(null);
    },
  });

  const removeMutation = useMutation({
    mutationFn: () => config.remove(),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: config.queryKey });
    },
  });

  const startMutation = useMutation({
    mutationFn: () => config.start(),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: config.queryKey });
    },
  });

  const stopMutation = useMutation({
    mutationFn: () => config.stop(),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: config.queryKey });
    },
  });

  const updateConfigMutation = useMutation({
    mutationFn: ({ port, autoStart }: { port: number; autoStart: boolean }) =>
      config.updateConfig(port, autoStart),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: config.queryKey });
    },
  });

  const updateMutation = useMutation({
    mutationFn: () => config.update(),
    onSuccess: (data) => {
      queryClient.setQueryData(config.queryKey, data);
    },
    onSettled: () => {
      setDownloadProgress(null);
    },
  });

  const allMutations = [
    installMutation,
    removeMutation,
    startMutation,
    stopMutation,
    updateConfigMutation,
    updateMutation,
  ];
  const isOperating = allMutations.some((m) => m.isPending);
  const mutationError = getFirstMutationError(allMutations);

  return {
    status: statusQuery.data ?? null,
    isOperating,
    error: mutationError
      ? getErrorMessage(mutationError, i18n.t("An error occurred. Please try again."))
      : null,
    downloadProgress,
    install: (port: number, autoStart: boolean, callbacks?: MutationCallbacks) =>
      installMutation.mutate({ port, autoStart }, callbacks),
    remove: (callbacks?: MutationCallbacks) => removeMutation.mutate(undefined, callbacks),
    start: (callbacks?: MutationCallbacks) => startMutation.mutate(undefined, callbacks),
    stop: (callbacks?: MutationCallbacks) => stopMutation.mutate(undefined, callbacks),
    updateConfig: (port: number, autoStart: boolean, callbacks?: MutationCallbacks) =>
      updateConfigMutation.mutate({ port, autoStart }, callbacks),
    update: (callbacks?: MutationCallbacks) => updateMutation.mutate(undefined, callbacks),
    resetError: () => {
      for (const m of allMutations) m.reset();
    },
  };
}
