import { useMutation, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
import type { CompanionToolInfo } from "@/bindings";
import type { VersionedItem } from "@/types";
import { useServiceOpsStore } from "@/stores/service-operations";
import { getErrorMessage } from "@/lib/utils";
import { getFirstMutationError, toolOperationCallbacks } from "@/lib/mutation-utils";
import { useVersionedRuntimeOps } from "@/hooks/queries/use-versioned-runtime";

interface CompanionConfig {
  operatingId: string;
  downloadId: string;
  queryKey: readonly unknown[];
  companionQuery: UseQueryResult<CompanionToolInfo>;
  refreshFn: (check: boolean) => Promise<CompanionToolInfo>;
  installOrUpdate: () => Promise<unknown>;
  remove?: () => Promise<unknown>;
}

interface RuntimeWithCompanionConfig<T extends VersionedItem> {
  runtime: {
    toolId: string;
    downloadToolId: string;
    queryKey: readonly unknown[];
    versionKey: keyof T & string;
    versionsQuery: UseQueryResult<T[]>;
    refreshFn: (check: boolean) => Promise<T[]>;
    api: {
      download: (v: string) => Promise<unknown>;
      update: (v: string) => Promise<unknown>;
      remove: (v: string) => Promise<unknown>;
      setDefault: (v: string) => Promise<unknown>;
    };
  };
  companion: CompanionConfig;
}

export function useRuntimeWithCompanion<T extends VersionedItem>(
  config: RuntimeWithCompanionConfig<T>,
) {
  const queryClient = useQueryClient();
  const { runtime, companion } = config;
  const { data: versions = [] } = runtime.versionsQuery;
  const { data: companionInfo } = companion.companionQuery;

  const ops = useVersionedRuntimeOps<T>({
    toolId: runtime.toolId,
    downloadToolId: runtime.downloadToolId,
    queryKey: runtime.queryKey,
    versionKey: runtime.versionKey,
    api: runtime.api,
  });

  const companionDownloadProgress = useServiceOpsStore(
    (s) => s.downloadProgress[companion.downloadId] ?? null,
  );
  const companionInstallPhase = useServiceOpsStore(
    (s) => s.installPhases[companion.downloadId] ?? null,
  );

  const refreshMutation = useMutation({
    mutationFn: () => Promise.all([runtime.refreshFn(true), companion.refreshFn(true)]),
    onSuccess: ([v, c]) => {
      queryClient.setQueryData(runtime.queryKey, v);
      queryClient.setQueryData(companion.queryKey, c);
    },
  });

  const installOrUpdateCompanionMutation = useMutation({
    mutationFn: () => companion.installOrUpdate(),
    ...toolOperationCallbacks(
      companion.operatingId,
      companion.downloadId,
      queryClient,
      companion.queryKey,
    ),
  });

  // Always created so the hook order stays stable; only exposed (and thus
  // callable) when the companion supports removal.
  const removeCompanionMutation = useMutation<
    unknown,
    Error,
    void,
    { previous?: CompanionToolInfo }
  >({
    mutationFn: () => {
      if (!companion.remove) {
        return Promise.reject(new Error("Companion removal is not supported"));
      }
      return companion.remove();
    },
    onMutate: async () => {
      await queryClient.cancelQueries({ queryKey: companion.queryKey });
      const previous = queryClient.getQueryData<CompanionToolInfo>(companion.queryKey);
      queryClient.setQueryData<CompanionToolInfo>(companion.queryKey, (old) =>
        old ? { ...old, is_installed: false, version: "" } : old,
      );
      return { previous };
    },
    onError: (_err, _vars, context) => {
      if (context?.previous) {
        queryClient.setQueryData(companion.queryKey, context.previous);
      }
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: companion.queryKey });
    },
  });

  const allMutations: { error: Error | null }[] = [
    ...ops.coreMutations,
    refreshMutation,
    installOrUpdateCompanionMutation,
    removeCompanionMutation,
  ];
  const mutationError = getFirstMutationError(allMutations);

  return {
    versions,
    companionInfo: companionInfo ?? null,
    isRefreshing: refreshMutation.isPending,
    isOperating: ops.isOperating,
    downloadProgress: ops.downloadProgress,
    installPhase: ops.installPhase,
    companionDownloadProgress,
    companionInstallPhase,
    error: mutationError ? getErrorMessage(mutationError, "Operation failed") : null,
    refresh: () => refreshMutation.mutate(),
    download: ops.download,
    update: ops.update,
    remove: ops.remove,
    setDefault: ops.setDefault,
    installOrUpdateCompanion: () => installOrUpdateCompanionMutation.mutate(),
    removeCompanion: companion.remove ? () => removeCompanionMutation.mutate() : undefined,
  };
}
