import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useServiceOpsStore, type DownloadProgress } from "@/stores/service-operations";
import { fireAndForgetOptimisticListUpdate, optimisticListUpdate } from "@/lib/mutation-utils";

interface VersionedItem {
  is_installed: boolean;
  update_available: boolean;
  is_default: boolean;
}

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

  const downloadMutation = useMutation({
    mutationFn: (version: string) => api.download(version),
    ...fireAndForgetOptimisticListUpdate<T, string>(queryClient, queryKey, toolId, (items, v) =>
      items.map((item) => (item[versionKey] === v ? { ...item, is_installed: true } : item)),
    ),
  });

  const updateMutation = useMutation({
    mutationFn: (version: string) => api.update(version),
    ...fireAndForgetOptimisticListUpdate<T, string>(queryClient, queryKey, toolId, (items, v) =>
      items.map((item) => (item[versionKey] === v ? { ...item, update_available: false } : item)),
    ),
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
    coreMutations: [downloadMutation, updateMutation, removeMutation, setDefaultMutation],
    download: (v: string) => downloadMutation.mutate(v),
    update: (v: string) => updateMutation.mutate(v),
    remove: (v: string) => removeMutation.mutate(v),
    setDefault: (v: string) => setDefaultMutation.mutate(v),
  };
}
