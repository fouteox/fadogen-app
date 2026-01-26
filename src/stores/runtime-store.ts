import i18n from "i18next";
import { listen } from "@tauri-apps/api/event";
import { getErrorMessage } from "@/lib/utils";
import type { DownloadProgress } from "@/types";

export interface RuntimeStoreConfig<
  TVersion extends { is_installed: boolean },
  TSecondaryInfo,
  TVersionId extends string = string
> {
  resourceName: string;
  versionIdKey: keyof TVersion;
  sortVersions: (versions: TVersion[]) => TVersion[];
  api: {
    listVersions: (checkUpdates?: boolean) => Promise<TVersion[]>;
    downloadVersion: (id: TVersionId) => Promise<unknown>;
    updateVersion: (id: TVersionId) => Promise<unknown>;
    removeVersion: (id: TVersionId) => Promise<unknown>;
    setDefaultVersion: (id: TVersionId) => Promise<unknown>;
    getSecondaryInfo: (checkUpdates?: boolean) => Promise<TSecondaryInfo>;
  };
  events: {
    progress: string;
    complete: string;
  };
}

export interface RuntimeState<TVersion, TSecondaryInfo> {
  versions: TVersion[];
  secondaryInfo: TSecondaryInfo | null;
  isLoading: boolean;
  isRefreshing: boolean;
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  error: string | null;
}

export interface RuntimeActions<TVersionId extends string = string> {
  initialize: () => Promise<void>;
  reload: () => Promise<void>;
  refresh: () => Promise<void>;
  download: (id: TVersionId) => Promise<void>;
  update: (id: TVersionId) => Promise<void>;
  remove: (id: TVersionId) => void;
  setDefault: (id: TVersionId) => Promise<void>;
}

type SetState<T> = (partial: Partial<T> | ((state: T) => Partial<T>)) => void;
type GetState<T> = () => T;

export function createRuntimeStoreSlice<
  TVersion extends { is_installed: boolean },
  TSecondaryInfo,
  TVersionId extends string = string,
  TFullState extends RuntimeState<TVersion, TSecondaryInfo> & RuntimeActions<TVersionId> =
    RuntimeState<TVersion, TSecondaryInfo> & RuntimeActions<TVersionId>
>(config: RuntimeStoreConfig<TVersion, TSecondaryInfo, TVersionId>) {
  const { resourceName, versionIdKey, sortVersions, api } = config;

  const loadVersions = async (checkUpdates = false) => {
    const versions = await api.listVersions(checkUpdates);
    return sortVersions(versions);
  };

  return (set: SetState<TFullState>, get: GetState<TFullState>) => ({
    // State
    versions: [] as TVersion[],
    secondaryInfo: null as TSecondaryInfo | null,
    isLoading: true,
    isRefreshing: false,
    isOperating: false,
    downloadProgress: null as DownloadProgress | null,
    error: null as string | null,

    // Actions
    initialize: async () => {
      if (get().versions.length > 0) return;
      try {
        set({ isLoading: true, error: null } as Partial<TFullState>);
        const [versions, secondaryInfo] = await Promise.all([
          loadVersions(),
          api.getSecondaryInfo(),
        ]);
        set({ versions, secondaryInfo, isLoading: false } as Partial<TFullState>);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to load {{resource}}", { resource: resourceName })
        );
        set({ isLoading: false, error: message } as Partial<TFullState>);
      }
    },

    reload: async () => {
      try {
        const [versions, secondaryInfo] = await Promise.all([
          loadVersions(),
          api.getSecondaryInfo(),
        ]);
        set({ versions, secondaryInfo } as Partial<TFullState>);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to load {{resource}}", { resource: resourceName })
        );
        set({ error: message } as Partial<TFullState>);
      }
    },

    refresh: async () => {
      try {
        set({ isRefreshing: true } as Partial<TFullState>);
        const [versions, secondaryInfo] = await Promise.all([
          loadVersions(true),
          api.getSecondaryInfo(true),
        ]);
        set({ versions, secondaryInfo, isRefreshing: false } as Partial<TFullState>);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to load {{resource}}", { resource: resourceName })
        );
        set({ error: message, isRefreshing: false } as Partial<TFullState>);
      }
    },

    download: async (id: TVersionId) => {
      if (get().isOperating) return;
      try {
        set({ isOperating: true, error: null } as Partial<TFullState>);
        await api.downloadVersion(id);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to download {{name}}", { name: `${resourceName} ${id}` })
        );
        set({ isOperating: false, downloadProgress: null, error: message } as Partial<TFullState>);
      }
    },

    update: async (id: TVersionId) => {
      if (get().isOperating) return;
      try {
        set({ isOperating: true, error: null } as Partial<TFullState>);
        await api.updateVersion(id);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to update {{name}}", { name: `${resourceName} ${id}` })
        );
        set({ isOperating: false, downloadProgress: null, error: message } as Partial<TFullState>);
      }
    },

    remove: (id: TVersionId) => {
      const versions = get().versions.map((v) =>
        v[versionIdKey] === id ? { ...v, is_installed: false } : v
      );
      set({ versions } as Partial<TFullState>);
      api.removeVersion(id);
    },

    setDefault: async (id: TVersionId) => {
      if (get().isOperating) return;
      try {
        set({ isOperating: true, error: null } as Partial<TFullState>);
        await api.setDefaultVersion(id);
        await get().reload();
        set({ isOperating: false } as Partial<TFullState>);
      } catch (error) {
        const message = getErrorMessage(
          error,
          i18n.t("Failed to set {{name}} as default", { name: `${resourceName} ${id}` })
        );
        set({ isOperating: false, error: message } as Partial<TFullState>);
      }
    },
  });
}

export function setupRuntimeEventListeners<
  TVersion extends { is_installed: boolean },
  TSecondaryInfo,
  TFullState extends RuntimeState<TVersion, TSecondaryInfo> & RuntimeActions
>(
  events: { progress: string; complete: string },
  set: SetState<TFullState>,
  get: GetState<TFullState>
) {
  listen<DownloadProgress>(events.progress, (event) => {
    set({ downloadProgress: event.payload } as Partial<TFullState>);
  });

  listen<string>(events.complete, async () => {
    set({ isOperating: false, downloadProgress: null } as Partial<TFullState>);
    await get().reload();
  });
}
