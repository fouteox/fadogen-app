import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { watchedDirectoryKeys } from "@/lib/query-keys";
import { watchedDirectoryQueries } from "@/lib/queries/watched-directories";
import type { WatchedDirectory } from "@/types";

export function useWatchedDirectories() {
  return useQuery(watchedDirectoryQueries.list());
}

export function useAddWatchedDirectory() {
  const queryClient = useQueryClient();

  return useMutation({
    networkMode: "always",
    mutationFn: () => api.pickAndWatchDirectory(),
    onSuccess: (newDir) => {
      queryClient.setQueryData<WatchedDirectory[]>(watchedDirectoryKeys.list(), (old) => {
        if (!old) return [newDir];
        if (old.some((d) => d.id === newDir.id)) return old;
        return [...old, newDir];
      });
    },
  });
}

export function useRemoveWatchedDirectory() {
  const queryClient = useQueryClient();

  return useMutation({
    networkMode: "always",
    mutationFn: (id: string) => api.removeWatchedDirectory(id),
    // Settled, not success: the deletion commits before the Container-mode
    // orphan cleanup runs, so a cleanup failure surfaces as an error while
    // the directory row is already gone, the list must refetch either way
    // or a retry would target an entry that no longer exists.
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: watchedDirectoryKeys.list() });
    },
  });
}
