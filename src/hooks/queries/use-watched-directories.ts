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
    mutationFn: (id: string) => api.removeWatchedDirectory(id),
    onSuccess: (_data, id) => {
      queryClient.setQueryData<WatchedDirectory[]>(watchedDirectoryKeys.list(), (old) =>
        old?.filter((d) => d.id !== id),
      );
    },
  });
}
