import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { vpKeys, bunKeys } from "@/lib/query-keys";

export const vpQueries = {
  status: () =>
    queryOptions({
      queryKey: vpKeys.status(),
      queryFn: () => api.getVpStatus(),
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

export const bunQueries = {
  info: () =>
    queryOptions({
      queryKey: bunKeys.info(),
      queryFn: () => api.getBunInfo(),
    }),
};
