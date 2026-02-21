import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { nodeKeys, bunKeys } from "@/lib/query-keys";

export const nodeQueries = {
  versions: () =>
    queryOptions({
      queryKey: nodeKeys.versions(),
      queryFn: () => api.listNodeVersions(),
    }),
};

export const bunQueries = {
  info: () =>
    queryOptions({
      queryKey: bunKeys.info(),
      queryFn: () => api.getBunInfo(),
    }),
};
