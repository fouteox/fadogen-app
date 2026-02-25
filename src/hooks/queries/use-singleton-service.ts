import { useCallback } from "react";
import i18n from "i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { InstallPhase } from "@/bindings";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { getErrorMessage } from "@/lib/utils";
import { getFirstMutationError } from "@/lib/mutation-utils";
import { useServiceOpsStore } from "@/stores/service-operations";

export interface SingletonServiceConfig<TStatus> {
  queryKey: readonly string[];
  serviceId: string;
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

  const storeKey = config.queryKey.join(".");
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress[storeKey] ?? null);
  const installPhase = useServiceOpsStore(
    (s) => s.installPhases[config.serviceId] ?? null,
  ) as InstallPhase | null;
  const isStoreOperating = useServiceOpsStore((s) => s.operatingServices.has(storeKey));
  const { addOperating, removeOperating, setDownloadProgress, clearDownloadProgress } =
    useServiceOpsStore.getState();

  const handleDownloadProgress = useCallback(
    (payload: { bytesDownloaded: number; totalBytes: number; percentage: number }) => {
      setDownloadProgress(storeKey, payload);
    },
    [storeKey, setDownloadProgress],
  );
  useTauriEvent(config.downloadEventChannel, handleDownloadProgress);

  const invalidateOnSettled = () => {
    removeOperating(storeKey);
    queryClient.invalidateQueries({ queryKey: config.queryKey });
  };

  const clearProgressOnSettled = () => {
    removeOperating(storeKey);
    clearDownloadProgress(storeKey);
    useServiceOpsStore.getState().clearInstallPhase(config.serviceId);
  };

  const installMutation = useMutation({
    mutationFn: ({ port, autoStart }: { port: number; autoStart: boolean }) =>
      config.install(port, autoStart),
    onMutate: () => addOperating(storeKey),
    onSuccess: (data) => {
      queryClient.setQueryData(config.queryKey, data);
    },
    onSettled: clearProgressOnSettled,
  });

  const removeMutation = useMutation({
    mutationFn: () => config.remove(),
    onMutate: () => addOperating(storeKey),
    onSettled: invalidateOnSettled,
  });

  const startMutation = useMutation({
    mutationFn: () => config.start(),
    onMutate: () => addOperating(storeKey),
    onSettled: invalidateOnSettled,
  });

  const stopMutation = useMutation({
    mutationFn: () => config.stop(),
    onMutate: () => addOperating(storeKey),
    onSettled: invalidateOnSettled,
  });

  const updateConfigMutation = useMutation({
    mutationFn: ({ port, autoStart }: { port: number; autoStart: boolean }) =>
      config.updateConfig(port, autoStart),
    onMutate: () => addOperating(storeKey),
    onSettled: invalidateOnSettled,
  });

  const updateMutation = useMutation({
    mutationFn: () => config.update(),
    onMutate: () => addOperating(storeKey),
    onSuccess: (data) => {
      queryClient.setQueryData(config.queryKey, data);
    },
    onSettled: clearProgressOnSettled,
  });

  const allMutations = [
    installMutation,
    removeMutation,
    startMutation,
    stopMutation,
    updateConfigMutation,
    updateMutation,
  ];
  const isOperating = isStoreOperating || allMutations.some((m) => m.isPending);
  const mutationError = getFirstMutationError(allMutations);

  return {
    status: statusQuery.data ?? null,
    isOperating,
    error: mutationError
      ? getErrorMessage(mutationError, i18n.t("An error occurred. Please try again."))
      : null,
    downloadProgress,
    installPhase,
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
