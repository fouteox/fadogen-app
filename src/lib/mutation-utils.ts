import type { QueryClient } from "@tanstack/react-query";
import { useServiceOpsStore } from "@/stores/service-operations";

export function getFirstMutationError(mutations: { error: Error | null }[]): Error | null {
  return mutations.find((m) => m.error)?.error ?? null;
}

/**
 * Mutation callbacks for fire-and-forget operations where the operating
 * flag is reset by a backend event (e.g., download-complete), not by
 * mutation success.
 */
export function fireAndForgetCallbacks(storeId: string) {
  return {
    onMutate: () => useServiceOpsStore.getState().addOperating(storeId),
    onError: () => useServiceOpsStore.getState().removeOperating(storeId),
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

/**
 * Optimistic list update with fire-and-forget operating flag.
 * The operating flag is set on mutate and only cleared on error
 * (success clearing is handled by a backend event, not onSettled).
 */
export function fireAndForgetOptimisticListUpdate<T, V = unknown>(
  queryClient: QueryClient,
  queryKey: readonly unknown[],
  storeId: string,
  updater: (items: T[], variable: V) => T[],
) {
  const ff = fireAndForgetCallbacks(storeId);
  const base = optimisticListCallbacks<T, V>(queryClient, queryKey, updater);
  return {
    onMutate: async (variable: V) => {
      ff.onMutate();
      return base.onMutate(variable);
    },
    onError: (err: Error, vars: V, context: { previous?: T[] } | undefined) => {
      ff.onError();
      base.onError(err, vars, context);
    },
  };
}
