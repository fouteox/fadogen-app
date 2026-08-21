import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { LucideIcon } from "lucide-react";
import { singletonServiceKeys } from "@/lib/query-keys";
import { singletonServiceLoader } from "@/lib/queries/singleton-service";
import { SingletonServicePage } from "@/components/singleton-service-page";

type SingletonApi<TStatus> = {
  getStatus: () => Promise<TStatus>;
  install: (port?: number, autoStart?: boolean) => Promise<TStatus>;
  remove: () => Promise<void>;
  start: () => Promise<void>;
  stop: () => Promise<void>;
  updateConfig: (port: number, autoStart: boolean) => Promise<void>;
  update: () => Promise<TStatus>;
  checkUpdate: () => Promise<string | null>;
  getLogs: () => Promise<string[]>;
  clearLogs: () => Promise<void>;
};

type SingletonServiceKeys = typeof singletonServiceKeys;

/**
 * Keys of {@link singletonServiceKeys} that name a real singleton service: a
 * zero-argument query-key factory. This deliberately excludes `all` (a key-array,
 * not a function) and `logs` (a factory that takes a service id), so a route can
 * only be declared for an actual service.
 */
export type ServiceKey = {
  [K in keyof SingletonServiceKeys]: SingletonServiceKeys[K] extends () => readonly string[]
    ? K
    : never;
}[keyof SingletonServiceKeys];

interface SingletonRouteDefinition<TStatus> {
  icon: LucideIcon;
  serviceId: ServiceKey;
  api: SingletonApi<TStatus>;
  defaultPort: number;
  getPort: (s: TStatus) => number | null;
  learnMoreUrl: string;
  envVariables: string;
  windowsUnsupported?: boolean;
  i18n: (t: TFunction) => {
    serviceName: string;
    portLabel: string;
    portHint?: string;
    windowsMessage?: string;
    emptyTitle: string;
    emptyDescription: string;
    removeDescription: string;
  };
}

export function createSingletonRoute<
  TStatus extends {
    status: string;
    config: { version: string; autoStart: boolean } | null;
    latestVersion: string | null;
    updateAvailable: boolean;
  },
>(def: SingletonRouteDefinition<TStatus>) {
  const queryKey = singletonServiceKeys[def.serviceId]();

  const baseConfig = {
    icon: def.icon,
    queryKey,
    serviceId: def.serviceId,
    getStatus: def.api.getStatus,
    install: def.api.install,
    remove: def.api.remove,
    start: def.api.start,
    stop: def.api.stop,
    updateConfig: def.api.updateConfig,
    update: def.api.update,
    checkUpdate: def.api.checkUpdate,
    logsQueryKey: singletonServiceKeys.logs(def.serviceId),
    getLogs: def.api.getLogs,
    clearLogs: def.api.clearLogs,
    logEventChannel: `${def.serviceId}:log`,
    defaultPort: def.defaultPort,
    getPort: def.getPort,
    learnMoreUrl: def.learnMoreUrl,
    envVariables: def.envVariables,
    windowsUnsupported: def.windowsUnsupported,
  };

  const loader = singletonServiceLoader(baseConfig);

  function Component() {
    const { t } = useTranslation();
    const i18n = def.i18n(t);
    return (
      <SingletonServicePage
        config={{
          ...baseConfig,
          ...i18n,
        }}
      />
    );
  }

  return { loader, Component };
}
