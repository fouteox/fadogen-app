import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import type { LucideIcon } from "lucide-react";
import { singletonServiceKeys, type CredentialedService } from "@/lib/query-keys";
import { singletonServiceLoader, singletonServiceQueries } from "@/lib/queries/singleton-service";
import { SingletonServicePage } from "@/components/singleton-service-page";
import type { SharedNativeBuild } from "@/lib/native-builds";
import type { EnvSource } from "@/components/env-variables-dialog";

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
 * zero-argument query-key factory. This deliberately excludes `all`, a key-array
 * rather than a function, and the factories that take a service id, `logs` and
 * `credentials`, so a route can only be declared for an actual service.
 */
export type ServiceKey = {
  [K in keyof SingletonServiceKeys]: SingletonServiceKeys[K] extends () => readonly string[]
    ? K
    : never;
}[keyof SingletonServiceKeys];

/**
 * Where the page's block of variables comes from: the backend composes it for
 * a credentialed service, and the definition writes it for any other, whose
 * variables never change.
 */
type EnvDefinition =
  | { serviceId: CredentialedService; envVariables?: never }
  | { serviceId: Exclude<ServiceKey, CredentialedService>; envVariables: string };

function envSource(
  def: EnvDefinition,
): EnvSource<ReturnType<typeof singletonServiceQueries.credentials>> {
  return def.envVariables === undefined
    ? { query: singletonServiceQueries.credentials(def.serviceId) }
    : { variables: def.envVariables };
}

type SingletonRouteDefinition<TStatus> = EnvDefinition & {
  icon: LucideIcon;
  api: SingletonApi<TStatus>;
  defaultPort: number;
  getPort: (s: TStatus) => number | null;
  learnMoreUrl: string;
  /** The build whose presence on this platform decides whether the service
   *  runs natively or in the pods; a service without one is always native. */
  nativeBuild?: SharedNativeBuild;
  /** Gestures of this service alone, offered only while it runs and no
   *  operation is under way. */
  runningActions?: ReactNode;
  i18n: (t: TFunction) => {
    serviceName: string;
    portLabel: string;
    portHint?: string;
    emptyTitle: string;
    emptyDescription: string;
    removeDescription: string;
    envNote?: string;
  };
};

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
    env: envSource(def),
    nativeBuild: def.nativeBuild,
    runningActions: def.runningActions,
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
