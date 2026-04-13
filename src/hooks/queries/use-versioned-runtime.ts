import { useMutation, useQueryClient } from "@tanstack/react-query";
import type { DownloadProgress, InstallPhase } from "@/bindings";
import type { VersionedItem } from "@/types";
import { useServiceOpsStore } from "@/stores/service-operations";
import { optimisticListUpdate, toolOperationSettled } from "@/lib/mutation-utils";

interface VersionedRuntimeConfig<T extends VersionedItem> {
  toolId: string;
  downloadToolId: string;
  queryKey: readonly unknown[];
  versionKey: keyof T & string;
  api: {
    download: (v: string) => Promise<unknown>;
    update: (v: string) => Promise<unknown>;
    remove: (v: string) => Promise<unknown>;
    setDefault: (v: string) => Promise<unknown>;
  };
}

interface VersionedRuntimeOps {
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  installPhase: InstallPhase | null;
  coreMutations: { error: Error | null }[];
  download: (v: string) => void;
  update: (v: string) => void;
  remove: (v: string) => void;
  setDefault: (v: string) => void;
}

export function useVersionedRuntimeOps<T extends VersionedItem>(
  config: VersionedRuntimeConfig<T>,
): VersionedRuntimeOps {
  const queryClient = useQueryClient();
  const { toolId, downloadToolId, queryKey, versionKey, api } = config;

  const isOperating = useServiceOpsStore((s) => s.operatingServices.has(toolId));
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress[downloadToolId] ?? null);
  const installPhase = useServiceOpsStore((s) => s.installPhases[downloadToolId] ?? null);

  const onSettled = toolOperationSettled(toolId, queryClient, queryKey);

  const clearProgressOnError = () => {
    useServiceOpsStore.getState().clearDownloadProgress(downloadToolId);
    useServiceOpsStore.getState().clearInstallPhase(downloadToolId);
  };

  const downloadMutation = useMutation({
    mutationFn: (version: string) => api.download(version),
    onMutate: async (version) => {
      useServiceOpsStore.getState().addOperating(toolId);
      await queryClient.cancelQueries({ queryKey });
      const previous = queryClient.getQueryData<T[]>(queryKey);
      queryClient.setQueryData<T[]>(queryKey, (old) =>
        old
          ? old.map((item) =>
              item[versionKey] === version ? { ...item, is_installed: true } : item,
            )
          : old,
      );
      return { previous };
    },
    onError: (_err, _vars, context) => {
      useServiceOpsStore.getState().removeOperating(toolId);
      clearProgressOnError();
      if (context?.previous) queryClient.setQueryData(queryKey, context.previous);
    },
    onSettled,
  });

  const updateMutation = useMutation({
    mutationFn: (version: string) => api.update(version),
    onMutate: async (version) => {
      useServiceOpsStore.getState().addOperating(toolId);
      await queryClient.cancelQueries({ queryKey });
      const previous = queryClient.getQueryData<T[]>(queryKey);
      queryClient.setQueryData<T[]>(queryKey, (old) =>
        old
          ? old.map((item) =>
              item[versionKey] === version ? { ...item, update_available: false } : item,
            )
          : old,
      );
      return { previous };
    },
    onError: (_err, _vars, context) => {
      useServiceOpsStore.getState().removeOperating(toolId);
      clearProgressOnError();
      if (context?.previous) queryClient.setQueryData(queryKey, context.previous);
    },
    onSettled,
  });

  const removeMutation = useMutation({
    mutationFn: (version: string) => api.remove(version),
    ...optimisticListUpdate<T, string>(queryClient, queryKey, (items, v) =>
      items.map((item) => (item[versionKey] === v ? { ...item, is_installed: false } : item)),
    ),
  });

  const setDefaultMutation = useMutation({
    mutationFn: (version: string) => api.setDefault(version),
    ...optimisticListUpdate<T, string>(queryClient, queryKey, (items, v) =>
      items.map((item) => ({ ...item, is_default: item[versionKey] === v })),
    ),
  });

  return {
    isOperating,
    downloadProgress,
    installPhase,
    coreMutations: [downloadMutation, updateMutation, removeMutation, setDefaultMutation],
    download: (v: string) => downloadMutation.mutate(v),
    update: (v: string) => updateMutation.mutate(v),
    remove: (v: string) => removeMutation.mutate(v),
    setDefault: (v: string) => setDefaultMutation.mutate(v),
  };
}
