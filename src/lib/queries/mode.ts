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
  // Read again at every form: a probe the network failed answers "served",
  // an open question not being a warning, and that answer must not outlive
  // the outage. A read that failed outright is not retried into.
  nativeBuilds: () =>
    queryOptions({
      queryKey: modeKeys.nativeBuilds(),
      queryFn: () => api.getNativeBuilds(),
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
