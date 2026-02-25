import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { integrationKeys } from "@/lib/query-keys";
import type { IntegrationType } from "@/types";

export const integrationQueries = {
  list: () =>
    queryOptions({
      queryKey: integrationKeys.list(),
      queryFn: () => api.listIntegrations(),
    }),
  providers: () =>
    queryOptions({
      queryKey: integrationKeys.providers(),
      queryFn: () => api.getProviders(),
      staleTime: Infinity,
    }),
  providerCapabilities: (type: IntegrationType) =>
    queryOptions({
      queryKey: integrationKeys.providerCapabilities(type),
      queryFn: () => api.getProviderCapabilities(type),
      staleTime: Infinity,
    }),
  vpsProviders: () =>
    queryOptions({
      queryKey: integrationKeys.vpsProviders(),
      queryFn: () => api.listVpsProviderTypes(),
      staleTime: Infinity,
    }),
};
