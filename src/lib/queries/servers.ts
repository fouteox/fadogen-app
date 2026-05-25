import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { serverKeys } from "@/lib/query-keys";

export const serverQueries = {
  list: () =>
    queryOptions({
      queryKey: serverKeys.list(),
      queryFn: () => api.listServers(),
    }),
  regions: (integrationId: string) =>
    queryOptions({
      queryKey: serverKeys.regions(integrationId),
      queryFn: () => api.listServerRegions(integrationId),
      enabled: !!integrationId,
    }),
  sizes: (integrationId: string) =>
    queryOptions({
      queryKey: serverKeys.sizes(integrationId),
      queryFn: () => api.listServerSizes(integrationId),
      enabled: !!integrationId,
    }),
  forIntegration: (integrationId: string) =>
    queryOptions({
      queryKey: serverKeys.forIntegration(integrationId),
      queryFn: () => api.getServersForIntegration(integrationId),
      enabled: !!integrationId,
    }),
  cloudflareZones: (integrationId: string) =>
    queryOptions({
      queryKey: serverKeys.cloudflareZones(integrationId),
      queryFn: () => api.listCloudflareZones(integrationId),
      enabled: !!integrationId,
    }),
};
