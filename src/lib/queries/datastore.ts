import { queryOptions, type QueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { datastoreKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";

export function ensureDatastoreData(queryClient: QueryClient) {
  return Promise.all([
    queryClient.ensureQueryData(datastoreQueries.databases()),
    queryClient.ensureQueryData(datastoreQueries.caches()),
    queryClient.ensureQueryData(datastoreQueries.available()),
    queryClient.ensureQueryData(modeQueries.status()),
  ]);
}

export const datastoreQueries = {
  databases: () =>
    queryOptions({
      queryKey: datastoreKeys.databases(),
      queryFn: () => api.listDatabases(),
    }),
  caches: () =>
    queryOptions({
      queryKey: datastoreKeys.caches(),
      queryFn: () => api.listCaches(),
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
  credentials: (id: string) =>
    queryOptions({
      queryKey: datastoreKeys.credentials(id),
      queryFn: () => api.getServiceCredentials(id),
      enabled: !!id,
    }),
  suggestPort: (serviceType: string) =>
    queryOptions({
      queryKey: datastoreKeys.suggestPort(serviceType),
      queryFn: () => api.suggestServicePort(serviceType),
      enabled: !!serviceType,
    }),
  portValidation: (port: number, excludeServiceId?: string) =>
    queryOptions({
      queryKey: datastoreKeys.portValidation(port, excludeServiceId),
      queryFn: () => api.validateServicePort(port, excludeServiceId),
      enabled: port > 0,
    }),
};
