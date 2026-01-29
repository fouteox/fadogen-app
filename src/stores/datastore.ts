import i18n from "i18next";
import { create } from "zustand";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import {
  listDatabases,
  listCaches,
  getAvailableServices,
  installService,
  updateService as updateServiceApi,
  removeService as removeServiceApi,
  startService as startServiceApi,
  stopService as stopServiceApi,
  updateServiceConfig as updateServiceConfigApi,
  getDatastoreStartupErrors,
  clearDatastoreStartupError,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import {
  SERVICE_CATEGORY,
  SERVICE_STATUS,
  type ServiceVersionInfo,
  type AvailableServiceVersion,
  type ServiceDownloadProgress,
  type ServiceCategory,
} from "@/types";

function createInstallingPlaceholder(
  service: AvailableServiceVersion,
  port: number,
  autoStart: boolean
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

interface DatastoreState {
  services: ServiceVersionInfo[];
  availableServices: AvailableServiceVersion[];
  isLoading: boolean;
  isRefreshing: boolean;
  isOperating: boolean;
  downloadProgress: ServiceDownloadProgress | null;
  error: string | null;
  serviceErrors: Record<string, string>;
}

interface DatastoreActions {
  initialize: () => Promise<void>;
  refresh: (category: ServiceCategory) => Promise<void>;
  install: (service: AvailableServiceVersion, port: number, autoStart: boolean) => Promise<void>;
  update: (id: string) => Promise<void>;
  remove: (id: string, deleteData: boolean) => void;
  start: (id: string) => Promise<void>;
  stop: (id: string) => Promise<void>;
  updateConfig: (id: string, port: number, autoStart: boolean) => Promise<void>;
  getDatabases: () => ServiceVersionInfo[];
  getCaches: () => ServiceVersionInfo[];
  getServiceById: (id: string) => ServiceVersionInfo | undefined;
  getServiceDisplayNameById: (id: string) => string;
  clearServiceError: (id: string) => void;
  reset: () => void;
}

type DatastoreStore = DatastoreState & DatastoreActions;

const initialState: DatastoreState = {
  services: [],
  availableServices: [],
  isLoading: true,
  isRefreshing: false,
  isOperating: false,
  downloadProgress: null,
  error: null,
  serviceErrors: {},
};

export const useDatastoreStore = create<DatastoreStore>()((set, get) => {
  let unlistenProgress: UnlistenFn | null = null;

  const setupEventListeners = async () => {
    if (unlistenProgress) return;

    unlistenProgress = await listen<ServiceDownloadProgress>(
      "service-download-progress",
      (event) => {
        set({ downloadProgress: event.payload });
      }
    );

    await listen<string>(
      "service-install-complete",
      async (event) => {
        set({ isOperating: false, downloadProgress: null });
        const service = get().services.find((s) => s.id === event.payload);
        if (service) {
          await get().refresh(service.category);
        }
      }
    );

    await listen<{ id: string; status: string }>(
      "service:status-changed",
      (event) => {
        const { id, status } = event.payload;
        set((state) => ({
          services: state.services.map((s) =>
            s.id === id
              ? {
                  ...s,
                  status:
                    status === "running"
                      ? SERVICE_STATUS.RUNNING
                      : SERVICE_STATUS.STOPPED,
                }
              : s
          ),
        }));
      }
    );
  };

  setupEventListeners();

  return {
    ...initialState,

    initialize: async () => {
      if (get().services.length > 0) return;

      try {
        set({ isLoading: true, error: null });

        const [databases, caches, availableServices, startupErrors] = await Promise.all([
          listDatabases(),
          listCaches(),
          getAvailableServices(),
          getDatastoreStartupErrors(),
        ]);

        // Convert startup errors to serviceErrors
        const serviceErrors: Record<string, string> = {};
        for (const [id, error] of Object.entries(startupErrors)) {
          serviceErrors[id] = getErrorMessage(error, i18n.t("Failed to start {{name}}", { name: id }));
        }

        set({
          services: [...databases, ...caches],
          availableServices,
          isLoading: false,
          serviceErrors,
        });
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to load services")
        );
        set({ isLoading: false, error: message });
      }
    },

    refresh: async (category: ServiceCategory) => {
      try {
        set({ isRefreshing: true, error: null });
        const services =
          category === SERVICE_CATEGORY.DATABASE
            ? await listDatabases(true)
            : await listCaches(true);
        set((state) => ({
          services: [
            ...state.services.filter((s) => s.category !== category),
            ...services,
          ],
          isRefreshing: false,
        }));
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to refresh services")
        );
        set({ isRefreshing: false, error: message });
      }
    },

    install: async (service: AvailableServiceVersion, port: number, autoStart: boolean) => {
      if (get().isOperating) return;

      const serviceId = `${service.serviceType}-${service.major}`;
      const placeholder = createInstallingPlaceholder(service, port, autoStart);

      set((state) => ({
        isOperating: true,
        error: null,
        services: [...state.services, placeholder],
      }));

      try {
        await installService(service.serviceType, service.major, port, autoStart);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to install {{name}}", { name: `${service.displayName} ${service.major}` })
        );
        set((state) => ({
          isOperating: false,
          downloadProgress: null,
          error: message,
          services: state.services.filter((s) => s.id !== serviceId),
        }));
      }
    },

    update: async (id: string) => {
      if (get().isOperating) return;
      try {
        set({ isOperating: true, error: null });
        await updateServiceApi(id);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to update {{name}}", { name: id })
        );
        set({ isOperating: false, downloadProgress: null, error: message });
      }
    },

    remove: (id: string, deleteData: boolean) => {
      set((state) => ({
        services: state.services.filter((s) => s.id !== id),
      }));
      removeServiceApi(id, deleteData);
    },

    start: async (id: string) => {
      if (get().isOperating) return;
      try {
        set((state) => ({
          isOperating: true,
          serviceErrors: { ...state.serviceErrors, [id]: undefined! },
        }));
        await startServiceApi(id);
        set((state) => {
          const { [id]: _, ...rest } = state.serviceErrors;
          return {
            services: state.services.map((s) =>
              s.id === id ? { ...s, status: SERVICE_STATUS.RUNNING } : s
            ),
            isOperating: false,
            serviceErrors: rest,
          };
        });
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to start {{name}}", { name: id })
        );
        set((state) => ({
          isOperating: false,
          serviceErrors: { ...state.serviceErrors, [id]: message },
        }));
      }
    },

    stop: async (id: string) => {
      if (get().isOperating) return;
      try {
        set((state) => ({
          isOperating: true,
          serviceErrors: { ...state.serviceErrors, [id]: undefined! },
        }));
        await stopServiceApi(id);
        set((state) => {
          const { [id]: _, ...rest } = state.serviceErrors;
          return {
            services: state.services.map((s) =>
              s.id === id ? { ...s, status: SERVICE_STATUS.STOPPED } : s
            ),
            isOperating: false,
            serviceErrors: rest,
          };
        });
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to stop {{name}}", { name: id })
        );
        set((state) => ({
          isOperating: false,
          serviceErrors: { ...state.serviceErrors, [id]: message },
        }));
      }
    },

    updateConfig: async (id: string, port: number, autoStart: boolean) => {
      if (get().isOperating) return;
      try {
        set((state) => ({
          isOperating: true,
          serviceErrors: { ...state.serviceErrors, [id]: undefined! },
        }));
        await updateServiceConfigApi(id, port, autoStart);
        set((state) => {
          const { [id]: _, ...rest } = state.serviceErrors;
          return {
            services: state.services.map((s) =>
              s.id === id ? { ...s, port, autoStart } : s
            ),
            isOperating: false,
            serviceErrors: rest,
          };
        });
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to update configuration")
        );
        set((state) => ({
          isOperating: false,
          serviceErrors: { ...state.serviceErrors, [id]: message },
        }));
      }
    },

    getDatabases: () => {
      return get().services.filter((s) => s.category === SERVICE_CATEGORY.DATABASE);
    },

    getCaches: () => {
      return get().services.filter((s) => s.category === SERVICE_CATEGORY.CACHE);
    },

    getServiceById: (id: string) => {
      return get().services.find((s) => s.id === id);
    },

    getServiceDisplayNameById: (id: string) => {
      const service = get().services.find((s) => s.id === id);
      if (!service) {
        throw new Error(`Service not found: ${id}`);
      }
      return `${service.displayName} ${service.major}`;
    },

    clearServiceError: (id: string) => {
      set((state) => {
        const { [id]: _, ...rest } = state.serviceErrors;
        return { serviceErrors: rest };
      });
      // Fire and forget - clear on backend too
      clearDatastoreStartupError(id);
    },

    reset: () => {
      set(initialState);
    },
  };
});
