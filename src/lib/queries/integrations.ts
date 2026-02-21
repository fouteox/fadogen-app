import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { integrationKeys } from "@/lib/query-keys";

export const integrationQueries = {
  list: () =>
    queryOptions({
      queryKey: integrationKeys.list(),
      queryFn: () => api.listIntegrations(),
    }),
};
