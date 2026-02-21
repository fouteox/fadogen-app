import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { tunnelKeys } from "@/lib/query-keys";

export const tunnelQueries = {
  allStatuses: () =>
    queryOptions({
      queryKey: tunnelKeys.statuses(),
      queryFn: () => api.getAllTunnelStatuses(),
    }),
};
