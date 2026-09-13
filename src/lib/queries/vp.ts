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
  // Local and fast: what `vp env list` reports as installed.
  envList: () =>
    queryOptions({
      queryKey: vpKeys.envList(),
      queryFn: () => api.vpEnvList(),
    }),
  // Registry-bound: what `vp env list-remote` reports as installable.
  envListRemote: () =>
    queryOptions({
      queryKey: vpKeys.envListRemote(),
      queryFn: () => api.vpEnvListRemote(),
    }),
};
