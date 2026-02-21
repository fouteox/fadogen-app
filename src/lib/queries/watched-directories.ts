import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { watchedDirectoryKeys } from "@/lib/query-keys";

export const watchedDirectoryQueries = {
  list: () =>
    queryOptions({
      queryKey: watchedDirectoryKeys.list(),
      queryFn: () => api.listWatchedDirectories(),
    }),
};
