import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { caddyKeys } from "@/lib/query-keys";

export const caddyQueries = {
  status: () =>
    queryOptions({
      networkMode: "always",
      queryKey: caddyKeys.status(),
      queryFn: () => api.getCaddyStatus(),
    }),
  logs: () =>
    queryOptions({
      queryKey: caddyKeys.logs(),
      queryFn: () => api.getCaddyLogs(),
    }),
};
