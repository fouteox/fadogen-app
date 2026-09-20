import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { modeKeys } from "@/lib/query-keys";
import { UNIT_LOGS_REFETCH_INTERVAL } from "@/lib/constants";

export const modeQueries = {
  status: () =>
    queryOptions({
      queryKey: modeKeys.status(),
      queryFn: () => api.getModeStatus(),
    }),
  // What the platform's metadata serves does not move within a session,
  // and a read that failed is an open question a form does not retry into.
  nativeBuilds: () =>
    queryOptions({
      queryKey: modeKeys.nativeBuilds(),
      queryFn: () => api.getNativeBuilds(),
      staleTime: Infinity,
      retry: false,
    }),
  unitLogs: (service: string) =>
    queryOptions({
      queryKey: modeKeys.unitLogs(service),
      queryFn: () => api.getUnitLogs(service),
      refetchInterval: UNIT_LOGS_REFETCH_INTERVAL,
    }),
  projectContainerState: (projectId: string) =>
    queryOptions({
      queryKey: modeKeys.projectContainerState(projectId),
      queryFn: () => api.getProjectContainerState(projectId),
    }),
};
