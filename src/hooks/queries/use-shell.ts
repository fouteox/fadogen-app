import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { shellKeys } from "@/lib/query-keys";
import { shellQueries } from "@/lib/queries/shell";

/** The startup files the user still has to complete by hand. */
export function useShellWarnings() {
  return useQuery(shellQueries.warnings());
}

/** Records that the user configured their uncovered login shell. */
export function useDismissUncoveredShell() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: api.dismissUncoveredShell,
    onSettled: () => queryClient.invalidateQueries({ queryKey: shellKeys.warnings() }),
  });
}
