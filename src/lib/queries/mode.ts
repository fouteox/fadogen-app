import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { modeKeys } from "@/lib/query-keys";
import { UNIT_LOGS_REFETCH_INTERVAL } from "@/lib/constants";

export const modeQueries = {
  status: () =>
    queryOptions({
      networkMode: "always",
      queryKey: modeKeys.status(),
      queryFn: () => api.getModeStatus(),
    }),
  // Read again at every form: a probe the network failed answers "served",
  // an open question not being a warning, and that answer must not outlive
  // the outage, nor sit out the freshness the app gives every query while
  // the plan of a way back probes again. A read that failed outright is not
  // retried into.
  nativeBuilds: () =>
    queryOptions({
      queryKey: modeKeys.nativeBuilds(),
      queryFn: () => api.getNativeBuilds(),
      staleTime: 0,
      retry: false,
    }),
  unitLogs: (service: string) =>
    queryOptions({
      networkMode: "always",
      queryKey: modeKeys.unitLogs(service),
      queryFn: () => api.getUnitLogs(service),
      refetchInterval: UNIT_LOGS_REFETCH_INTERVAL,
    }),
  projectContainerState: (projectId: string) =>
    queryOptions({
      networkMode: "always",
      queryKey: modeKeys.projectContainerState(projectId),
      queryFn: () => api.getProjectContainerState(projectId),
    }),
};
