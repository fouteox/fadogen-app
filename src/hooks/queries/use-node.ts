import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { nodeKeys, bunKeys } from "@/lib/query-keys";
import { nodeQueries, bunQueries } from "@/lib/queries/node";
import { useServiceOpsStore } from "@/stores/service-operations";
import { getErrorMessage } from "@/lib/utils";
import { getFirstMutationError, toolOperationCallbacks } from "@/lib/mutation-utils";
import { useVersionedRuntimeOps } from "@/hooks/queries/use-versioned-runtime";
import { OPERATING_IDS, DOWNLOAD_IDS } from "@/lib/service-ids";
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

  const ops = useVersionedRuntimeOps<NodeVersion>({
    toolId: OPERATING_IDS.JS,
    downloadToolId: DOWNLOAD_IDS.NODE,
    queryKey: nodeKeys.versions(),
    versionKey: "major",
    api: {
      download: api.downloadNodeVersion,
      update: api.updateNodeVersion,
      remove: api.removeNodeVersion,
      setDefault: api.setDefaultNodeVersion,
    },
  });

  const bunDownloadProgress = useServiceOpsStore(
    (s) => s.downloadProgress[DOWNLOAD_IDS.BUN] ?? null,
  );
  const bunInstallPhase = useServiceOpsStore((s) => s.installPhases[DOWNLOAD_IDS.BUN] ?? null);

  const refreshMutation = useMutation({
    mutationFn: () => Promise.all([api.listNodeVersions(true), api.getBunInfo(true)]),
    onSuccess: ([v, b]) => {
      queryClient.setQueryData(nodeKeys.versions(), v);
      queryClient.setQueryData(bunKeys.info(), b);
    },
  });

  const installBunMutation = useMutation({
    mutationFn: () => api.installBun(),
    ...toolOperationCallbacks(OPERATING_IDS.JS, DOWNLOAD_IDS.BUN, queryClient, bunKeys.info()),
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
    ...ops.coreMutations,
    refreshMutation,
    installBunMutation,
    removeBunMutation,
  ];
  const mutationError = getFirstMutationError(allMutations);

  return {
    versions,
    bunInfo: bunInfo ?? null,
    isRefreshing: refreshMutation.isPending,
    isOperating: ops.isOperating,
    downloadProgress: ops.downloadProgress,
    installPhase: ops.installPhase,
    bunDownloadProgress,
    bunInstallPhase,
    error: mutationError ? getErrorMessage(mutationError, "Operation failed") : null,
    refresh: () => refreshMutation.mutate(),
    download: ops.download,
    update: ops.update,
    remove: ops.remove,
    setDefault: ops.setDefault,
    installBun: () => installBunMutation.mutate(),
    removeBun: () => removeBunMutation.mutate(),
  };
}
