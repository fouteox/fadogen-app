export const phpKeys = {
  all: ["php"] as const,
  versions: () => [...phpKeys.all, "versions"] as const,
};

export const shellKeys = {
  all: ["shell"] as const,
  warnings: () => [...shellKeys.all, "warnings"] as const,
};

export const composerKeys = {
  all: ["composer"] as const,
  info: () => [...composerKeys.all, "info"] as const,
};

export const vpKeys = {
  all: ["vp"] as const,
  status: () => [...vpKeys.all, "status"] as const,
  updateCheck: () => [...vpKeys.all, "update-check"] as const,
  envList: () => [...vpKeys.all, "env-list"] as const,
  envListRemote: () => [...vpKeys.all, "env-list-remote"] as const,
};

export const projectKeys = {
  all: ["projects"] as const,
  list: () => [...projectKeys.all, "list"] as const,
  detail: (id: string) => [...projectKeys.all, "detail", id] as const,
  activity: () => [...projectKeys.all, "activity"] as const,
  manual: (id: string) => [...projectKeys.all, "manual", id] as const,
  proxyNotice: (id: string) => [...projectKeys.all, "proxyNotice", id] as const,
  processes: (id: string) => [...projectKeys.all, "processes", id] as const,
  nativeOctane: (id: string) => [...projectKeys.all, "native-octane", id] as const,
};

export const datastoreKeys = {
  all: ["datastore"] as const,
  databases: () => [...datastoreKeys.all, "databases"] as const,
  caches: () => [...datastoreKeys.all, "caches"] as const,
  available: () => [...datastoreKeys.all, "available"] as const,
  startupErrors: () => [...datastoreKeys.all, "startup-errors"] as const,
  credentials: (id: string) => [...datastoreKeys.all, "credentials", id] as const,
  suggestPort: (serviceType: string) =>
    [...datastoreKeys.all, "suggest-port", serviceType] as const,
  portValidation: (port: number, excludeServiceId?: string) =>
    [...datastoreKeys.all, "port-validation", port, excludeServiceId] as const,
};

export const caddyKeys = {
  all: ["caddy"] as const,
  status: () => [...caddyKeys.all, "status"] as const,
  logs: () => [...caddyKeys.all, "logs"] as const,
};

export const modeKeys = {
  all: ["mode"] as const,
  status: () => [...modeKeys.all, "status"] as const,
  nativeBuilds: () => [...modeKeys.all, "native-builds"] as const,
  unitLogs: (service: string) => [...modeKeys.all, "unit-logs", service] as const,
  projectContainerStates: () => [...modeKeys.all, "project-container-state"] as const,
  projectContainerState: (projectId: string) =>
    [...modeKeys.projectContainerStates(), projectId] as const,
};

export const settingsKeys = {
  all: ["settings"] as const,
};

export const teamKeys = {
  all: ["teams"] as const,
  list: () => [...teamKeys.all, "list"] as const,
  detail: (id: string) => [...teamKeys.all, "detail", id] as const,
  currentTeam: () => [...teamKeys.all, "current"] as const,
};

export const integrationKeys = {
  all: ["integrations"] as const,
  list: () => [...integrationKeys.all, "list"] as const,
  providers: () => [...integrationKeys.all, "providers"] as const,
  providerCapabilities: (type: string) => [...integrationKeys.all, "capabilities", type] as const,
  vpsProviders: () => [...integrationKeys.all, "vps-providers"] as const,
};

export const serverKeys = {
  all: ["servers"] as const,
  list: () => [...serverKeys.all, "list"] as const,
  regions: (integrationId: string) => [...serverKeys.all, "regions", integrationId] as const,
  sizes: (integrationId: string) => [...serverKeys.all, "sizes", integrationId] as const,
  forIntegration: (integrationId: string) =>
    [...serverKeys.all, "for-integration", integrationId] as const,
  cloudflareZones: (integrationId: string) =>
    [...serverKeys.all, "cloudflare-zones", integrationId] as const,
  ipResolution: (serverId: string) => [...serverKeys.all, "ip", serverId] as const,
  agentIdentities: () => [...serverKeys.all, "agent-identities"] as const,
};

export const tunnelKeys = {
  assets: (id: string) => [...tunnelKeys.all, "assets", id] as const,
  all: ["tunnels"] as const,
  statuses: () => [...tunnelKeys.all, "statuses"] as const,
  start: (id: string) => [...tunnelKeys.all, "start", id] as const,
  password: (id: string) => [...tunnelKeys.all, "password", id] as const,
};

export const profileKeys = {
  all: ["profile"] as const,
  githubConnected: () => [...profileKeys.all, "github-connected"] as const,
};

export const identityKeys = {
  all: ["identity"] as const,
  hasKey: () => [...identityKeys.all, "has-key"] as const,
  publicKey: () => [...identityKeys.all, "public-key"] as const,
};

export const blobKeys = {
  all: ["blob"] as const,
  hasBlob: () => [...blobKeys.all, "has-blob"] as const,
  userBlob: () => [...blobKeys.all, "user-blob"] as const,
};

export const pkiKeys = {
  all: ["pki"] as const,
  status: () => [...pkiKeys.all, "status"] as const,
};

export const ideKeys = {
  all: ["ide"] as const,
  installed: () => [...ideKeys.all, "installed"] as const,
};

export const autostartKeys = {
  all: ["autostart"] as const,
  isEnabled: () => [...autostartKeys.all, "is-enabled"] as const,
};

export const appKeys = {
  all: ["app"] as const,
  version: () => [...appKeys.all, "version"] as const,
  bundleType: () => [...appKeys.all, "bundle-type"] as const,
};

export const watchedDirectoryKeys = {
  all: ["watched-directories"] as const,
  list: () => [...watchedDirectoryKeys.all, "list"] as const,
};

/** The shared services whose page shows a block the backend composes. */
export type CredentialedService = "garage" | "typesense";

export const singletonServiceKeys = {
  all: ["singleton-services"] as const,
  reverb: () => [...singletonServiceKeys.all, "reverb"] as const,
  garage: () => [...singletonServiceKeys.all, "garage"] as const,
  typesense: () => [...singletonServiceKeys.all, "typesense"] as const,
  mailpit: () => [...singletonServiceKeys.all, "mailpit"] as const,
  logs: (service: string) => [...singletonServiceKeys.all, "logs", service] as const,
  /** Under the service's own key, so what invalidates its status after a
   *  port change invalidates the block too. */
  credentials: (service: CredentialedService) =>
    [...singletonServiceKeys.all, service, "credentials"] as const,
};

export const serviceLogKeys = {
  all: ["service-logs"] as const,
  logs: (serviceId: string) => [...serviceLogKeys.all, serviceId] as const,
};
