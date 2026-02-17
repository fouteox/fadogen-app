import i18n from "i18next";
import { create } from "zustand";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { debug, error } from "@tauri-apps/plugin-log";
import { createEventListener } from "@/lib/store-events";
import { MODE_CHANGED } from "@/lib/tauri-events";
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

function addToSet(set: Set<string>, id: string): Set<string> {
  const newSet = new Set(set);
  newSet.add(id);
  return newSet;
}

function removeFromSet(set: Set<string>, id: string): Set<string> {
  const newSet = new Set(set);
  newSet.delete(id);
  return newSet;
}

function omitKey<T extends Record<string, unknown>>(obj: T, key: string): Omit<T, typeof key> {
  const { [key]: _, ...rest } = obj;
  return rest as Omit<T, typeof key>;
}

interface DatastoreState {
  services: ServiceVersionInfo[];
  availableServices: AvailableServiceVersion[];
  isLoading: boolean;
  isRefreshing: boolean;
  operatingServices: Set<string>;
  downloadProgress: ServiceDownloadProgress | null;
  error: string | null;
  serviceErrors: Record<string, string>;
}

interface DatastoreActions {
  initialize: () => Promise<void>;
  cleanup: () => void;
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
  isServiceOperating: (id: string) => boolean;
  isAnyOperating: () => boolean;
  clearServiceError: (id: string) => void;
  reset: () => void;
}

type DatastoreStore = DatastoreState & DatastoreActions;

const initialState: DatastoreState = {
  services: [],
  availableServices: [],
  isLoading: true,
  isRefreshing: false,
  operatingServices: new Set<string>(),
  downloadProgress: null,
  error: null,
  serviceErrors: {},
};

export const useDatastoreStore = create<DatastoreStore>()((set, get) => {
  const unlistenFns: UnlistenFn[] = [];

  const setupEventListeners = async () => {
    if (unlistenFns.length > 0) return;

    unlistenFns.push(
      await listen<ServiceDownloadProgress>(
        "service-download-progress",
        (event) => {
          set({ downloadProgress: event.payload });
        }
      )
    );

    unlistenFns.push(
      await listen<string>(
        "service-install-complete",
        async (event) => {
          const serviceId = event.payload;
          set((state) => ({
            operatingServices: removeFromSet(state.operatingServices, serviceId),
            downloadProgress: null,
          }));
          const service = get().services.find((s) => s.id === serviceId);
          if (service) {
            await get().refresh(service.category);
          }
        }
      )
    );

    unlistenFns.push(
      await listen<{ id: string; status: string }>(
        "service:status-changed",
        (event) => {
          debug(`[Datastore] Received status change: ${JSON.stringify(event.payload)}`);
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
      )
    );

    unlistenFns.push(
      await listen("metadata-loaded", async () => {
        const availableServices = await getAvailableServices();
        set({ availableServices });
      })
    );

    const onModeChanged = createEventListener(MODE_CHANGED, async () => {
      const [databases, caches] = await Promise.all([
        listDatabases(true),
        listCaches(true),
      ]);
      set({ services: [...databases, ...caches] });
    });
    await onModeChanged.setup();
  };

  setupEventListeners();

  return {
    ...initialState,

    initialize: async () => {
      if (get().services.length > 0) {
        set({ isLoading: false });
        return;
      }

      try {
        set({ isLoading: true, error: null });

        const [databases, caches, availableServices, startupErrors] = await Promise.all([
          listDatabases(),
          listCaches(),
          getAvailableServices(),
          getDatastoreStartupErrors(),
        ]);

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

    cleanup: () => {
      for (const unlisten of unlistenFns) {
        unlisten();
      }
      unlistenFns.length = 0;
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
      const serviceId = `${service.serviceType}-${service.major}`;
      if (get().operatingServices.has(serviceId)) return;

      const placeholder = createInstallingPlaceholder(service, port, autoStart);

      set((state) => ({
        operatingServices: addToSet(state.operatingServices, serviceId),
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
          operatingServices: removeFromSet(state.operatingServices, serviceId),
          downloadProgress: null,
          error: message,
          services: state.services.filter((s) => s.id !== serviceId),
        }));
      }
    },

    update: async (id: string) => {
      if (get().operatingServices.has(id)) return;
      try {
        set((state) => ({
          operatingServices: addToSet(state.operatingServices, id),
          error: null,
        }));
        await updateServiceApi(id);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to update {{name}}", { name: id })
        );
        set((state) => ({
          operatingServices: removeFromSet(state.operatingServices, id),
          downloadProgress: null,
          error: message,
        }));
      }
    },

    remove: (id: string, deleteData: boolean) => {
      set((state) => ({
        services: state.services.filter((s) => s.id !== id),
      }));
      removeServiceApi(id, deleteData).catch((err) => error(`${err}`));
    },

    start: async (id: string) => {
      if (get().operatingServices.has(id)) return;
      try {
        set((state) => ({
          operatingServices: addToSet(state.operatingServices, id),
          serviceErrors: omitKey(state.serviceErrors, id),
        }));
        await startServiceApi(id);
        set((state) => ({
          services: state.services.map((s) =>
            s.id === id ? { ...s, status: SERVICE_STATUS.RUNNING } : s
          ),
          operatingServices: removeFromSet(state.operatingServices, id),
          serviceErrors: omitKey(state.serviceErrors, id),
        }));
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to start {{name}}", { name: id })
        );
        set((state) => ({
          operatingServices: removeFromSet(state.operatingServices, id),
          serviceErrors: { ...state.serviceErrors, [id]: message },
        }));
      }
    },

    stop: async (id: string) => {
      if (get().operatingServices.has(id)) return;
      try {
        set((state) => ({
          operatingServices: addToSet(state.operatingServices, id),
          serviceErrors: omitKey(state.serviceErrors, id),
        }));
        await stopServiceApi(id);
        set((state) => ({
          services: state.services.map((s) =>
            s.id === id ? { ...s, status: SERVICE_STATUS.STOPPED } : s
          ),
          operatingServices: removeFromSet(state.operatingServices, id),
          serviceErrors: omitKey(state.serviceErrors, id),
        }));
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to stop {{name}}", { name: id })
        );
        set((state) => ({
          operatingServices: removeFromSet(state.operatingServices, id),
          serviceErrors: { ...state.serviceErrors, [id]: message },
        }));
      }
    },

    updateConfig: async (id: string, port: number, autoStart: boolean) => {
      if (get().operatingServices.has(id)) return;
      try {
        set((state) => ({
          operatingServices: addToSet(state.operatingServices, id),
          serviceErrors: omitKey(state.serviceErrors, id),
        }));
        await updateServiceConfigApi(id, port, autoStart);
        set((state) => ({
          services: state.services.map((s) =>
            s.id === id ? { ...s, port, autoStart } : s
          ),
          operatingServices: removeFromSet(state.operatingServices, id),
          serviceErrors: omitKey(state.serviceErrors, id),
        }));
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to update configuration")
        );
        set((state) => ({
          operatingServices: removeFromSet(state.operatingServices, id),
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

    isServiceOperating: (id: string) => get().operatingServices.has(id),

    isAnyOperating: () => get().operatingServices.size > 0,

    clearServiceError: (id: string) => {
      set((state) => ({ serviceErrors: omitKey(state.serviceErrors, id) }));
      clearDatastoreStartupError(id).catch((err) => error(`${err}`));
    },

    reset: () => {
      set(initialState);
    },
  };
});
