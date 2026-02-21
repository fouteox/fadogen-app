import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { phpKeys, composerKeys } from "@/lib/query-keys";
import { phpQueries, composerQueries } from "@/lib/queries/php";
import { useServiceOpsStore } from "@/stores/service-operations";
import { getErrorMessage } from "@/lib/utils";
import {
  getFirstMutationError,
  fireAndForgetCallbacks,
  fireAndForgetOptimisticListUpdate,
  optimisticListUpdate,
} from "@/lib/mutation-utils";
import type { PhpVersion } from "@/types";

export function usePhpVersions() {
  return useQuery({
    ...phpQueries.versions(),
    select: (data: PhpVersion[]) => [...data].sort((a, b) => b.version.localeCompare(a.version)),
  });
}

export function useComposerInfo() {
  return useQuery(composerQueries.info());
}

export function usePhpRuntime() {
  const queryClient = useQueryClient();
  const { data: versions = [] } = usePhpVersions();
  const { data: composerInfo } = useComposerInfo();

  const isOperating = useServiceOpsStore((s) => s.operatingServices.has("php"));
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress["php"] ?? null);
  const composerDownloadProgress = useServiceOpsStore(
    (s) => s.downloadProgress["composer"] ?? null,
  );

  const refreshMutation = useMutation({
    mutationFn: () => Promise.all([api.listPhpVersions(true), api.getComposerInfo(true)]),
    onSuccess: ([v, c]) => {
      queryClient.setQueryData(phpKeys.versions(), v);
      queryClient.setQueryData(composerKeys.info(), c);
    },
  });

  const phpOperatingCallbacks = fireAndForgetCallbacks("php");

  const downloadMutation = useMutation({
    mutationFn: (version: string) => api.downloadPhpVersion(version),
    ...fireAndForgetOptimisticListUpdate<PhpVersion, string>(
      queryClient,
      phpKeys.versions(),
      "php",
      (items, version) =>
        items.map((v) => (v.version === version ? { ...v, is_installed: true } : v)),
    ),
  });

  const updateMutation = useMutation({
    mutationFn: (version: string) => api.updatePhpVersion(version),
    ...fireAndForgetOptimisticListUpdate<PhpVersion, string>(
      queryClient,
      phpKeys.versions(),
      "php",
      (items, version) =>
        items.map((v) => (v.version === version ? { ...v, update_available: false } : v)),
    ),
  });

  const removeMutation = useMutation({
    mutationFn: (version: string) => api.removePhpVersion(version),
    ...optimisticListUpdate<PhpVersion, string>(queryClient, phpKeys.versions(), (items, version) =>
      items.map((v) => (v.version === version ? { ...v, is_installed: false } : v)),
    ),
  });

  const setDefaultMutation = useMutation({
    mutationFn: (version: string) => api.setDefaultPhpVersion(version),
    ...optimisticListUpdate<PhpVersion, string>(queryClient, phpKeys.versions(), (items, version) =>
      items.map((v) => ({ ...v, is_default: v.version === version })),
    ),
  });

  const updateComposerMutation = useMutation({
    mutationFn: () => api.updateComposer(),
    ...phpOperatingCallbacks,
  });

  const allMutations = [
    refreshMutation,
    downloadMutation,
    updateMutation,
    removeMutation,
    setDefaultMutation,
    updateComposerMutation,
  ];
  const mutationError = getFirstMutationError(allMutations);

  return {
    versions,
    composerInfo: composerInfo ?? null,
    isRefreshing: refreshMutation.isPending,
    isOperating,
    downloadProgress,
    composerDownloadProgress,
    error: mutationError ? getErrorMessage(mutationError, "Operation failed") : null,
    refresh: () => refreshMutation.mutate(),
    download: (version: string) => downloadMutation.mutate(version),
    update: (version: string) => updateMutation.mutate(version),
    remove: (version: string) => removeMutation.mutate(version),
    setDefault: (version: string) => setDefaultMutation.mutate(version),
    updateComposer: () => updateComposerMutation.mutate(),
  };
}
