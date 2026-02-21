import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { phpKeys, composerKeys } from "@/lib/query-keys";
import { phpQueries, composerQueries } from "@/lib/queries/php";
import { useServiceOpsStore } from "@/stores/service-operations";
import { getErrorMessage } from "@/lib/utils";
import { getFirstMutationError, fireAndForgetCallbacks } from "@/lib/mutation-utils";
import { useVersionedRuntimeOps } from "@/hooks/queries/use-versioned-runtime";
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

  const ops = useVersionedRuntimeOps<PhpVersion>({
    toolId: "php",
    downloadToolId: "php",
    queryKey: phpKeys.versions(),
    versionKey: "version",
    api: {
      download: api.downloadPhpVersion,
      update: api.updatePhpVersion,
      remove: api.removePhpVersion,
      setDefault: api.setDefaultPhpVersion,
    },
  });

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

  const updateComposerMutation = useMutation({
    mutationFn: () => api.updateComposer(),
    ...fireAndForgetCallbacks("php"),
  });

  const allMutations = [...ops.coreMutations, refreshMutation, updateComposerMutation];
  const mutationError = getFirstMutationError(allMutations);

  return {
    versions,
    composerInfo: composerInfo ?? null,
    isRefreshing: refreshMutation.isPending,
    isOperating: ops.isOperating,
    downloadProgress: ops.downloadProgress,
    composerDownloadProgress,
    error: mutationError ? getErrorMessage(mutationError, "Operation failed") : null,
    refresh: () => refreshMutation.mutate(),
    download: ops.download,
    update: ops.update,
    remove: ops.remove,
    setDefault: ops.setDefault,
    updateComposer: () => updateComposerMutation.mutate(),
  };
}
