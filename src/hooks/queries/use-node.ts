import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { nodeKeys, bunKeys } from "@/lib/query-keys";
import { nodeQueries, bunQueries } from "@/lib/queries/node";
import { useServiceOpsStore } from "@/stores/service-operations";
import { getErrorMessage } from "@/lib/utils";
import {
  getFirstMutationError,
  fireAndForgetCallbacks,
  fireAndForgetOptimisticListUpdate,
  optimisticListUpdate,
} from "@/lib/mutation-utils";
import type { NodeVersion, BunInfo } from "@/types";

export function useNodeVersions() {
  return useQuery({
    ...nodeQueries.versions(),
    select: (data: NodeVersion[]) =>
      [...data].sort((a, b) => parseInt(b.major) - parseInt(a.major)),
  });
}

export function useBunInfo() {
  return useQuery(bunQueries.info());
}

export function useNodeRuntime() {
  const queryClient = useQueryClient();
  const { data: versions = [] } = useNodeVersions();
  const { data: bunInfo } = useBunInfo();

  const isOperating = useServiceOpsStore((s) => s.operatingServices.has("js"));
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress["node"] ?? null);
  const bunDownloadProgress = useServiceOpsStore((s) => s.downloadProgress["bun"] ?? null);

  const refreshMutation = useMutation({
    mutationFn: () => Promise.all([api.listNodeVersions(true), api.getBunInfo(true)]),
    onSuccess: ([v, b]) => {
      queryClient.setQueryData(nodeKeys.versions(), v);
      queryClient.setQueryData(bunKeys.info(), b);
    },
  });

  const jsOperatingCallbacks = fireAndForgetCallbacks("js");

  const downloadMutation = useMutation({
    mutationFn: (major: string) => api.downloadNodeVersion(major),
    ...fireAndForgetOptimisticListUpdate<NodeVersion, string>(
      queryClient,
      nodeKeys.versions(),
      "js",
      (items, major) =>
        items.map((v) => (v.major === major ? { ...v, is_installed: true } : v)),
    ),
  });

  const updateMutation = useMutation({
    mutationFn: (major: string) => api.updateNodeVersion(major),
    ...fireAndForgetOptimisticListUpdate<NodeVersion, string>(
      queryClient,
      nodeKeys.versions(),
      "js",
      (items, major) =>
        items.map((v) => (v.major === major ? { ...v, update_available: false } : v)),
    ),
  });

  const removeMutation = useMutation({
    mutationFn: (major: string) => api.removeNodeVersion(major),
    ...optimisticListUpdate<NodeVersion, string>(queryClient, nodeKeys.versions(), (items, major) =>
      items.map((v) => (v.major === major ? { ...v, is_installed: false } : v)),
    ),
  });

  const setDefaultMutation = useMutation({
    mutationFn: (major: string) => api.setDefaultNodeVersion(major),
    ...optimisticListUpdate<NodeVersion, string>(queryClient, nodeKeys.versions(), (items, major) =>
      items.map((v) => ({ ...v, is_default: v.major === major })),
    ),
  });

  const installBunMutation = useMutation({
    mutationFn: () => api.installBun(),
    ...jsOperatingCallbacks,
  });

  const removeBunMutation = useMutation({
    mutationFn: () => api.removeBun(),
    onMutate: async () => {
      await queryClient.cancelQueries({ queryKey: bunKeys.info() });
      const previous = queryClient.getQueryData<BunInfo>(bunKeys.info());
      queryClient.setQueryData<BunInfo>(bunKeys.info(), (old) =>
        old ? { ...old, is_installed: false, version: "" } : old,
      );
      return { previous };
    },
    onError: (_err, _vars, context) => {
      if (context?.previous) {
        queryClient.setQueryData(bunKeys.info(), context.previous);
      }
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: bunKeys.info() });
    },
  });

  const allMutations = [
    refreshMutation,
    downloadMutation,
    updateMutation,
    removeMutation,
    setDefaultMutation,
    installBunMutation,
    removeBunMutation,
  ];
  const mutationError = getFirstMutationError(allMutations);

  return {
    versions,
    bunInfo: bunInfo ?? null,
    isRefreshing: refreshMutation.isPending,
    isOperating,
    downloadProgress,
    bunDownloadProgress,
    error: mutationError ? getErrorMessage(mutationError, "Operation failed") : null,
    refresh: () => refreshMutation.mutate(),
    download: (major: string) => downloadMutation.mutate(major),
    update: (major: string) => updateMutation.mutate(major),
    remove: (major: string) => removeMutation.mutate(major),
    setDefault: (major: string) => setDefaultMutation.mutate(major),
    installBun: () => installBunMutation.mutate(),
    removeBun: () => removeBunMutation.mutate(),
  };
}
