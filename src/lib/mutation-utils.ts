import type { QueryClient } from "@tanstack/react-query";
import { useServiceOpsStore } from "@/stores/service-operations";

export function getFirstMutationError(mutations: { error: Error | null }[]): Error | null {
  return mutations.find((m) => m.error)?.error ?? null;
}

/**
 * Returns an onSettled handler that removes the operating flag
 * and invalidates the given query.
 *
 * Download progress and install phase are NOT cleared here —
 * on success the event bridge handles it (SERVICE_INSTALL_COMPLETE),
 * on error the caller's onError handler is responsible.
 */
export function toolOperationSettled(
  toolId: string,
  queryClient: QueryClient,
  queryKey: readonly unknown[],
): () => void {
  return () => {
    useServiceOpsStore.getState().removeOperating(toolId);
    queryClient.invalidateQueries({ queryKey });
  };
}

/**
 * Mutation callbacks for simple tool operations (no optimistic update).
 * Adds the operating flag on mutate, clears download state on error,
 * and removes operating flag + invalidates on settled.
 */
export function toolOperationCallbacks(
  toolId: string,
  downloadToolId: string,
  queryClient: QueryClient,
  queryKey: readonly unknown[],
) {
  return {
    onMutate: () => useServiceOpsStore.getState().addOperating(toolId),
    onError: () => {
      useServiceOpsStore.getState().removeOperating(toolId);
      useServiceOpsStore.getState().clearDownloadProgress(downloadToolId);
      useServiceOpsStore.getState().clearInstallPhase(downloadToolId);
    },
    onSettled: toolOperationSettled(toolId, queryClient, queryKey),
  };
}

/**
 * Core optimistic list update: cancel queries, snapshot previous state,
 * apply updater, and rollback on error.
 */
function optimisticListCallbacks<T, V = unknown>(
  queryClient: QueryClient,
  queryKey: readonly unknown[],
  updater: (items: T[], variable: V) => T[],
) {
  return {
    onMutate: async (variable: V) => {
      await queryClient.cancelQueries({ queryKey });
      const previous = queryClient.getQueryData<T[]>(queryKey);
      queryClient.setQueryData<T[]>(queryKey, (old) => (old ? updater(old, variable) : old));
      return { previous };
    },
    onError: (_err: Error, _vars: V, context: { previous?: T[] } | undefined) => {
      if (context?.previous) {
        queryClient.setQueryData(queryKey, context.previous);
      }
    },
  };
}

/**
 * Optimistic list update with query invalidation on settle.
 * Used for mutations where the backend responds synchronously.
 */
export function optimisticListUpdate<T, V = unknown>(
  queryClient: QueryClient,
  queryKey: readonly unknown[],
  updater: (items: T[], variable: V) => T[],
) {
  const base = optimisticListCallbacks<T, V>(queryClient, queryKey, updater);
  return {
    ...base,
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey });
    },
  };
}
