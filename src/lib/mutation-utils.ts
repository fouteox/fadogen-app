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

export function optimisticListUpdate<T, V = unknown>(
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
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey });
    },
  };
}
