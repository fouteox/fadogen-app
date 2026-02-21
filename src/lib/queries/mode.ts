import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { modeKeys } from "@/lib/query-keys";

export const modeQueries = {
  status: () =>
    queryOptions({
      queryKey: modeKeys.status(),
      queryFn: () => api.getModeStatus(),
    }),
  traefikLogs: () =>
    queryOptions({
      queryKey: modeKeys.traefikLogs(),
      queryFn: () => api.getTraefikLogs(),
    }),
};
