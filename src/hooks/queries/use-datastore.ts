import { useCallback, useMemo } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import i18n from "i18next";
import { toast } from "sonner";
import * as api from "@/lib/api";
import { datastoreKeys } from "@/lib/query-keys";
import { datastoreQueries } from "@/lib/queries/datastore";
import { patchServiceInDatastoreCache } from "@/lib/datastore-cache";
import { useServiceOpsStore } from "@/stores/service-operations";
import { getErrorMessage } from "@/lib/utils";
import {
  SERVICE_CATEGORY,
  SERVICE_STATUS,
  type AvailableServiceVersion,
  type ServiceCategory,
  type ServiceVersionInfo,
} from "@/types";
import { isServiceBusy, isTransientStatus } from "@/lib/service-status";

function serviceOperationCallbacks<TVariables>(
  getId: (vars: TVariables) => string,
  errorMessage: string,
) {
  return {
    onMutate: (vars: TVariables) => {
      const id = getId(vars);
      useServiceOpsStore.getState().addOperating(id);
      useServiceOpsStore.getState().clearServiceError(id);
    },
    onError: (err: Error, vars: TVariables) => {
      useServiceOpsStore
        .getState()
        .setServiceError(getId(vars), getErrorMessage(err, errorMessage));
    },
    onSettled: (_data: unknown, _err: Error | null, vars: TVariables) => {
      useServiceOpsStore.getState().removeOperating(getId(vars));
    },
  };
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
    status: SERVICE_STATUS.REQUESTED,
    installedAt: new Date().toISOString(),
    latestMinor: null,
    updateAvailable: false,
    // Only a supported major is offered for installation.
    support: { state: "supported" },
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

  const { services, databases, caches, isLoading: servicesLoading } = useServiceQueries();
  const availableQuery = useQuery(datastoreQueries.available());

  const operatingServices = useServiceOpsStore((s) => s.operatingServices);
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress);
  const installPhases = useServiceOpsStore((s) => s.installPhases);
  const serviceErrors = useServiceOpsStore((s) => s.serviceErrors);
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
      formatted[id] = getErrorMessage(err, i18n.t("Failed to start {{id}}", { id }));
    }
    return formatted;
  }, [startupErrors]);

  const mergedServiceErrors = useMemo(
    () => ({ ...formattedStartupErrors, ...serviceErrors }),
    [formattedStartupErrors, serviceErrors],
  );

  const getServiceById = useCallback((id: string) => services.find((s) => s.id === id), [services]);

  const projectGenerating = useServiceOpsStore((s) => s.projectGenerating);

  const isServiceOperating = useCallback(
    (id: string) =>
      isServiceBusy({
        status: services.find((s) => s.id === id)?.status,
        operating: operatingServices.has(id),
        projectGenerating,
      }),
    [services, operatingServices, projectGenerating],
  );

  const isAnyOperating = useMemo(
    () =>
      projectGenerating ||
      services.some((s) => isTransientStatus(s.status)) ||
      operatingServices.size > 0,
    [services, operatingServices, projectGenerating],
  );

  const refreshMutation = useMutation({
    mutationFn: (category: ServiceCategory) =>
      category === SERVICE_CATEGORY.DATABASE ? api.listDatabases(true) : api.listCaches(true),
    onSuccess: (data, category) => {
      const key =
        category === SERVICE_CATEGORY.DATABASE ? datastoreKeys.databases() : datastoreKeys.caches();
      queryClient.setQueryData(key, data);
    },
    onError: (err) => {
      // Surface the failure instead of silently leaving the list stale.
      toast.error(getErrorMessage(err, i18n.t("Failed to refresh services")));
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
    onError: (err, { service }, context) => {
      const serviceId = context?.serviceId ?? `${service.serviceType}-${service.major}`;
      if (context?.key) {
        queryClient.setQueryData<ServiceVersionInfo[]>(context.key, (old) =>
          old?.filter((s) => s.id !== serviceId),
        );
      }
      useServiceOpsStore
        .getState()
        .setServiceError(serviceId, getErrorMessage(err, i18n.t("Failed to install service")));
    },
  });

  const updateServiceMutation = useMutation({
    mutationFn: (id: string) => api.updateService(id),
    onMutate: (id) => {
      patchServiceInDatastoreCache(queryClient, id, (s) => ({
        ...s,
        status: SERVICE_STATUS.REQUESTED,
      }));
    },
    onError: (err, id) => {
      void queryClient.invalidateQueries({ queryKey: datastoreKeys.all });
      const message = getErrorMessage(err, i18n.t("Failed to update service"));
      useServiceOpsStore.getState().setServiceError(id, message);
      // The update is launched from the list, which shows no service
      // error: a refusal or a failure reads there, as a toast.
      toast.error(message);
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
    ...serviceOperationCallbacks((id: string) => id, i18n.t("Failed to start service")),
    onSuccess: (_data, id) => {
      patchServiceInDatastoreCache(queryClient, id, (s) => ({
        ...s,
        status: SERVICE_STATUS.RUNNING,
      }));
    },
  });

  const stopMutation = useMutation({
    mutationFn: (id: string) => api.stopService(id),
    ...serviceOperationCallbacks((id: string) => id, i18n.t("Failed to stop service")),
    onSuccess: (_data, id) => {
      patchServiceInDatastoreCache(queryClient, id, (s) => ({
        ...s,
        status: SERVICE_STATUS.STOPPED,
      }));
    },
  });

  const updateConfigMutation = useMutation({
    mutationFn: ({ id, port, autoStart }: { id: string; port: number; autoStart: boolean }) =>
      api.updateServiceConfig(id, port, autoStart),
    ...serviceOperationCallbacks(
      (vars: { id: string }) => vars.id,
      i18n.t("Failed to update configuration"),
    ),
    onSuccess: (_data, { id, port, autoStart }) => {
      patchServiceInDatastoreCache(queryClient, id, (s) => ({ ...s, port, autoStart }));
    },
  });

  const clearServiceErrorMutation = useMutation({
    mutationFn: (id: string) => api.clearDatastoreStartupError(id),
    onMutate: (id) => {
      useServiceOpsStore.getState().clearServiceError(id);
    },
    // Reconcile the optimistic clear against the backend on both paths: on error
    // to restore a still-present startup error, and on success so the persisted
    // startup-errors map matches the cleared state.
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: datastoreKeys.startupErrors() });
    },
  });

  return {
    services,
    availableServices,
    isRefreshing: refreshMutation.isPending,
    operatingServices,
    downloadProgress,
    installPhases,
    serviceErrors: mergedServiceErrors,
    refresh: (category: ServiceCategory) => refreshMutation.mutate(category),
    install: (service: AvailableServiceVersion, port: number, autoStart: boolean) => {
      const serviceId = `${service.serviceType}-${service.major}`;
      const existing = services.find((s) => s.id === serviceId);
      if (existing && isTransientStatus(existing.status)) return;
      installMutation.mutate({ service, port, autoStart });
    },
    update: (id: string) => {
      const svc = services.find((s) => s.id === id);
      if (svc && isTransientStatus(svc.status)) return;
      updateServiceMutation.mutate(id);
    },
    remove: (id: string, deleteData: boolean) => removeMutation.mutate({ id, deleteData }),
    start: (id: string) => startMutation.mutate(id),
    stop: (id: string) => stopMutation.mutate(id),
    updateConfig: (id: string, port: number, autoStart: boolean) =>
      updateConfigMutation.mutate({ id, port, autoStart }),
    databases,
    caches,
    getServiceById,
    isServiceOperating,
    isAnyOperating,
    clearServiceError: (id: string) => clearServiceErrorMutation.mutate(id),
  };
}
