import { queryOptions, skipToken, type QueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import type { ServiceType } from "@/bindings";
import { datastoreKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";
import type { ServiceVersionInfo } from "@/types";

export function ensureDatastoreData(queryClient: QueryClient) {
  return Promise.all([
    queryClient.query({ ...datastoreQueries.databases(), staleTime: "static" }),
    queryClient.query({ ...datastoreQueries.caches(), staleTime: "static" }),
    queryClient.query({ ...modeQueries.status(), staleTime: "static" }),
  ]);
}

export const datastoreQueries = {
  databases: () =>
    queryOptions({
      queryKey: datastoreKeys.databases(),
      queryFn: () => api.listDatabases() as Promise<ServiceVersionInfo[]>,
    }),
  caches: () =>
    queryOptions({
      queryKey: datastoreKeys.caches(),
      queryFn: () => api.listCaches() as Promise<ServiceVersionInfo[]>,
    }),
  available: () =>
    queryOptions({
      queryKey: datastoreKeys.available(),
      queryFn: () => api.getAvailableServices(),
    }),
  startupErrors: () =>
    queryOptions({
      queryKey: datastoreKeys.startupErrors(),
      queryFn: () => api.getDatastoreStartupErrors(),
    }),
  credentials: (id: string | undefined) =>
    queryOptions({
      queryKey: datastoreKeys.credentials(id ?? ""),
      queryFn: id !== undefined ? () => api.getServiceCredentials(id) : skipToken,
    }),
  suggestPort: (serviceType: ServiceType | undefined) =>
    queryOptions({
      queryKey: datastoreKeys.suggestPort(serviceType ?? ""),
      queryFn: serviceType !== undefined ? () => api.suggestServicePort(serviceType) : skipToken,
    }),
  portValidation: (port: number, excludeServiceId?: string) =>
    queryOptions({
      queryKey: datastoreKeys.portValidation(port, excludeServiceId),
      queryFn: () => api.validateServicePort(port, excludeServiceId),
      enabled: port > 0,
    }),
};
