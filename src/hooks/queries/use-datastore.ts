import { useCallback, useMemo } from "react";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { datastoreKeys } from "@/lib/query-keys";
import { datastoreQueries } from "@/lib/queries/datastore";
import { useDatastoreOpsStore } from "@/stores/datastore-operations";
import { getErrorMessage } from "@/lib/utils";
import {
  SERVICE_CATEGORY,
  SERVICE_STATUS,
  type AvailableServiceVersion,
  type ServiceCategory,
  type ServiceVersionInfo,
} from "@/types";

function updateServiceInBothKeys(
  queryClient: QueryClient,
  id: string,
  updater: (s: ServiceVersionInfo) => ServiceVersionInfo,
) {
  for (const key of [datastoreKeys.databases(), datastoreKeys.caches()]) {
    queryClient.setQueryData<ServiceVersionInfo[]>(key, (old) =>
      old?.map((s) => (s.id === id ? updater(s) : s)),
    );
  }
}

function createInstallingPlaceholder(
  service: AvailableServiceVersion,
  port: number,
  autoStart: boolean,
): ServiceVersionInfo {
  return {
    id: `${service.serviceType}-${service.major}`,
    serviceType: service.serviceType,
    category: service.category,
    displayName: service.displayName,
    major: service.major,
    minor: service.latest,
    port,
    autoStart,
    status: SERVICE_STATUS.INSTALLING,
    installedAt: new Date().toISOString(),
    latestMinor: null,
    updateAvailable: false,
  };
}

export function useServiceQueries() {
  const dbQuery = useQuery(datastoreQueries.databases());
  const cacheQuery = useQuery(datastoreQueries.caches());
  const databases = dbQuery.data ?? [];
  const caches = cacheQuery.data ?? [];
  const services = useMemo(() => [...databases, ...caches], [databases, caches]);
  const isLoading = dbQuery.isLoading || cacheQuery.isLoading;
  return { services, databases, caches, isLoading };
}

export function useAllServices() {
  return useServiceQueries().services;
}

export function getServiceDisplayName(services: ServiceVersionInfo[], id: string): string {
  const service = services.find((s) => s.id === id);
  if (!service) throw new Error(`Service not found: ${id}`);
  return `${service.displayName} ${service.major}`;
}

export function useDatastore() {
  const queryClient = useQueryClient();

  const { services, isLoading: servicesLoading } = useServiceQueries();
  const availableQuery = useQuery(datastoreQueries.available());

  const operatingServices = useDatastoreOpsStore((s) => s.operatingServices);
  const downloadProgress = useDatastoreOpsStore((s) => s.downloadProgress);
  const serviceErrors = useDatastoreOpsStore((s) => s.serviceErrors);
  const isLoading = servicesLoading || availableQuery.isLoading;
  const availableServices = availableQuery.data ?? [];

  const { data: startupErrors } = useQuery({
    ...datastoreQueries.startupErrors(),
    enabled: !isLoading,
  });

  const formattedStartupErrors = useMemo(() => {
    if (!startupErrors) return {};
    const formatted: Record<string, string> = {};
    for (const [id, err] of Object.entries(startupErrors)) {
      formatted[id] = getErrorMessage(err, `Failed to start ${id}`);
    }
    return formatted;
  }, [startupErrors]);

  const mergedServiceErrors = useMemo(
    () => ({ ...formattedStartupErrors, ...serviceErrors }),
    [formattedStartupErrors, serviceErrors],
  );

  const databases = useMemo(
    () => services.filter((s) => s.category === SERVICE_CATEGORY.DATABASE),
    [services],
  );

  const caches = useMemo(
    () => services.filter((s) => s.category === SERVICE_CATEGORY.CACHE),
    [services],
  );

  const getServiceById = useCallback((id: string) => services.find((s) => s.id === id), [services]);

  const getServiceDisplayNameById = useCallback(
    (id: string) => getServiceDisplayName(services, id),
    [services],
  );

  const isServiceOperating = useCallback(
    (id: string) => operatingServices.has(id),
    [operatingServices],
  );

  const isAnyOperating = useMemo(() => operatingServices.size > 0, [operatingServices]);

  const refreshMutation = useMutation({
    mutationFn: (category: ServiceCategory) =>
      category === SERVICE_CATEGORY.DATABASE ? api.listDatabases(true) : api.listCaches(true),
    onSuccess: (data, category) => {
      const key =
        category === SERVICE_CATEGORY.DATABASE ? datastoreKeys.databases() : datastoreKeys.caches();
      queryClient.setQueryData(key, data);
    },
  });

  const installMutation = useMutation({
    mutationFn: ({
      service,
      port,
      autoStart,
    }: {
      service: AvailableServiceVersion;
      port: number;
      autoStart: boolean;
    }) => api.installService(service.serviceType, service.major, port, autoStart),
    onMutate: ({ service, port, autoStart }) => {
      const serviceId = `${service.serviceType}-${service.major}`;
      useDatastoreOpsStore.getState().addOperating(serviceId);

      const placeholder = createInstallingPlaceholder(service, port, autoStart);
      const key =
        service.category === SERVICE_CATEGORY.DATABASE
          ? datastoreKeys.databases()
          : datastoreKeys.caches();
      queryClient.setQueryData<ServiceVersionInfo[]>(key, (old) =>
        old ? [...old, placeholder] : [placeholder],
      );

      return { serviceId, key };
    },
    onError: (_err, { service }, context) => {
      const serviceId = context?.serviceId ?? `${service.serviceType}-${service.major}`;
      useDatastoreOpsStore.getState().removeOperating(serviceId);
      if (context?.key) {
        queryClient.setQueryData<ServiceVersionInfo[]>(context.key, (old) =>
          old?.filter((s) => s.id !== serviceId),
        );
      }
    },
  });

  const updateServiceMutation = useMutation({
    mutationFn: (id: string) => api.updateService(id),
    onMutate: (id) => {
      useDatastoreOpsStore.getState().addOperating(id);
    },
    onError: (err, id) => {
      const opsStore = useDatastoreOpsStore.getState();
      opsStore.removeOperating(id);
      opsStore.setServiceError(id, getErrorMessage(err, "Failed to update service"));
    },
  });

  const removeMutation = useMutation({
    mutationFn: ({ id, deleteData }: { id: string; deleteData: boolean }) =>
      api.removeService(id, deleteData),
    onMutate: async ({ id }) => {
      await queryClient.cancelQueries({ queryKey: datastoreKeys.databases() });
      await queryClient.cancelQueries({ queryKey: datastoreKeys.caches() });
      const previousDatabases = queryClient.getQueryData<ServiceVersionInfo[]>(
        datastoreKeys.databases(),
      );
      const previousCaches = queryClient.getQueryData<ServiceVersionInfo[]>(datastoreKeys.caches());
      for (const key of [datastoreKeys.databases(), datastoreKeys.caches()]) {
        queryClient.setQueryData<ServiceVersionInfo[]>(key, (old) =>
          old?.filter((s) => s.id !== id),
        );
      }
      return { previousDatabases, previousCaches };
    },
    onError: (_err, _vars, context) => {
      if (context?.previousDatabases) {
        queryClient.setQueryData(datastoreKeys.databases(), context.previousDatabases);
      }
      if (context?.previousCaches) {
        queryClient.setQueryData(datastoreKeys.caches(), context.previousCaches);
      }
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: datastoreKeys.databases() });
      queryClient.invalidateQueries({ queryKey: datastoreKeys.caches() });
    },
  });

  const startMutation = useMutation({
    mutationFn: (id: string) => api.startService(id),
    onMutate: (id) => {
      useDatastoreOpsStore.getState().addOperating(id);
      useDatastoreOpsStore.getState().clearServiceError(id);
    },
    onSuccess: (_data, id) => {
      updateServiceInBothKeys(queryClient, id, (s) => ({
        ...s,
        status: SERVICE_STATUS.RUNNING,
      }));
    },
    onError: (err, id) => {
      useDatastoreOpsStore
        .getState()
        .setServiceError(id, getErrorMessage(err, "Failed to start service"));
    },
    onSettled: (_data, _err, id) => {
      useDatastoreOpsStore.getState().removeOperating(id);
    },
  });

  const stopMutation = useMutation({
    mutationFn: (id: string) => api.stopService(id),
    onMutate: (id) => {
      useDatastoreOpsStore.getState().addOperating(id);
      useDatastoreOpsStore.getState().clearServiceError(id);
    },
    onSuccess: (_data, id) => {
      updateServiceInBothKeys(queryClient, id, (s) => ({
        ...s,
        status: SERVICE_STATUS.STOPPED,
      }));
    },
    onError: (err, id) => {
      useDatastoreOpsStore
        .getState()
        .setServiceError(id, getErrorMessage(err, "Failed to stop service"));
    },
    onSettled: (_data, _err, id) => {
      useDatastoreOpsStore.getState().removeOperating(id);
    },
  });

  const updateConfigMutation = useMutation({
    mutationFn: ({ id, port, autoStart }: { id: string; port: number; autoStart: boolean }) =>
      api.updateServiceConfig(id, port, autoStart),
    onMutate: ({ id }) => {
      useDatastoreOpsStore.getState().addOperating(id);
      useDatastoreOpsStore.getState().clearServiceError(id);
    },
    onSuccess: (_data, { id, port, autoStart }) => {
      updateServiceInBothKeys(queryClient, id, (s) => ({ ...s, port, autoStart }));
    },
    onError: (err, { id }) => {
      useDatastoreOpsStore
        .getState()
        .setServiceError(id, getErrorMessage(err, "Failed to update configuration"));
    },
    onSettled: (_data, _err, { id }) => {
      useDatastoreOpsStore.getState().removeOperating(id);
    },
  });

  const clearServiceErrorMutation = useMutation({
    mutationFn: (id: string) => api.clearDatastoreStartupError(id),
    onMutate: (id) => {
      useDatastoreOpsStore.getState().clearServiceError(id);
    },
    onError: () => {
      queryClient.invalidateQueries({ queryKey: datastoreKeys.startupErrors() });
    },
  });

  return {
    services,
    availableServices,
    isRefreshing: refreshMutation.isPending,
    operatingServices,
    downloadProgress,
    serviceErrors: mergedServiceErrors,
    refresh: (category: ServiceCategory) => refreshMutation.mutate(category),
    install: (service: AvailableServiceVersion, port: number, autoStart: boolean) => {
      const serviceId = `${service.serviceType}-${service.major}`;
      if (useDatastoreOpsStore.getState().operatingServices.has(serviceId)) return;
      installMutation.mutate({ service, port, autoStart });
    },
    update: (id: string) => {
      if (useDatastoreOpsStore.getState().operatingServices.has(id)) return;
      updateServiceMutation.mutate(id);
    },
    remove: (id: string, deleteData: boolean) => removeMutation.mutate({ id, deleteData }),
    start: (id: string) => startMutation.mutate(id),
    stop: (id: string) => stopMutation.mutate(id),
    updateConfig: (id: string, port: number, autoStart: boolean) =>
      updateConfigMutation.mutate({ id, port, autoStart }),
    getDatabases: databases,
    getCaches: caches,
    getServiceById,
    getServiceDisplayNameById,
    isServiceOperating,
    isAnyOperating,
    clearServiceError: (id: string) => clearServiceErrorMutation.mutate(id),
  };
}
