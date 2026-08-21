import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { vpKeys } from "@/lib/query-keys";

export const vpQueries = {
  status: () =>
    queryOptions({
      queryKey: vpKeys.status(),
      queryFn: () => api.getVpStatus(),
    }),
  // Network-bound update check kept off the blocking render path: it is
  // prefetched (not awaited) by the route loader and read via a non-suspense
  // useQuery, so the page renders from local status immediately.
  updateCheck: () =>
    queryOptions({
      queryKey: vpKeys.updateCheck(),
      queryFn: () => api.checkVpUpdate(),
      staleTime: 60 * 60 * 1000,
    }),
  versions: () =>
    queryOptions({
      queryKey: vpKeys.versions(),
      queryFn: () => api.vpEnvList(),
    }),
  remoteVersions: () =>
    queryOptions({
      queryKey: vpKeys.remoteVersions(),
      queryFn: () => api.vpEnvListRemote(),
    }),
};
