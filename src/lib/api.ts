import { Channel } from "@tauri-apps/api/core";
import { commands } from "@/bindings";
import type { Result, AppError, DownloadProgress, ServiceType } from "@/bindings";
import { useServiceOpsStore } from "@/stores/service-operations";
import { DOWNLOAD_IDS } from "@/lib/service-ids";
import type {
  AddCustomServerParams,
  AddProviderServerParams,
  DevMode,
  GarageStatusResponse,
  Ide,
  IntegrationCredentials,
  IntegrationType,
  PhpConfig,
  ReverbStatusResponse,
  ServerStrategy,
  SettingsUpdate,
  TypesenseStatusResponse,
  UserBlob,
} from "@/types";

/**
 * Unwraps a tauri-specta Result, throwing the error if it failed.
 * This preserves the existing throw-based contract that React Query expects.
 */
function unwrap<T, E>(result: Result<T, E>): T {
  if (result.status === "ok") return result.data;
  throw result.error;
}

function withDownloadProgress<T>(
  serviceId: string,
  fn: (ch: Channel<DownloadProgress>) => Promise<Result<T, AppError>>,
): Promise<T> {
  const ch = new Channel<DownloadProgress>();
  ch.onmessage = (msg) => useServiceOpsStore.getState().setDownloadProgress(serviceId, msg);
  return fn(ch).then(unwrap);
}

// PHP
export const listPhpVersions = (checkUpdates: boolean | null = false) =>
  commands.listPhpVersions(checkUpdates).then(unwrap);
export const getDefaultPhpVersion = () => commands.getDefaultPhpVersion().then(unwrap);
export const setDefaultPhpVersion = (version: string) =>
  commands.setDefaultPhpVersion(version).then(unwrap);

// PHP Download
export const downloadPhpVersion = (version: string) =>
  withDownloadProgress(DOWNLOAD_IDS.PHP, (ch) => commands.downloadPhpVersion(version, ch));
export const updatePhpVersion = (version: string) =>
  withDownloadProgress(DOWNLOAD_IDS.PHP, (ch) => commands.updatePhpVersion(version, ch));
export const removePhpVersion = (version: string) =>
  commands.removePhpVersion(version).then(unwrap);
export const getAvailablePhpVersions = () => commands.getAvailablePhpVersions().then(unwrap);

// PHP Config
export const getPhpConfig = (version: string) => commands.getPhpConfig(version).then(unwrap);
export const updatePhpConfig = (version: string, config: PhpConfig) =>
  commands.updatePhpConfig(version, config).then(unwrap);
export const openPhpConfigDir = (version: string) =>
  commands.openPhpConfigDir(version).then(unwrap);

// PHP FPM
export const startPhpFpm = (version: string) => commands.startPhpFpm(version).then(unwrap);
export const stopPhpFpm = (version: string) => commands.stopPhpFpm(version).then(unwrap);
export const stopAllPhpFpm = () => commands.stopAllPhpFpm().then(unwrap);
export const getPhpFpmStatus = (version: string) => commands.getPhpFpmStatus(version).then(unwrap);

// Composer
export const getComposerInfo = (checkUpdates: boolean | null = false) =>
  commands.getComposerInfo(checkUpdates).then(unwrap);
export const updateComposer = () =>
  withDownloadProgress(DOWNLOAD_IDS.COMPOSER, (ch) => commands.updateComposer(ch));

// Node.js
export const listNodeVersions = (checkUpdates: boolean | null = false) =>
  commands.listNodeVersions(checkUpdates).then(unwrap);
export const getDefaultNodeVersion = () => commands.getDefaultNodeVersion().then(unwrap);
export const setDefaultNodeVersion = (major: string) =>
  commands.setDefaultNodeVersion(major).then(unwrap);
export const downloadNodeVersion = (major: string) =>
  withDownloadProgress(DOWNLOAD_IDS.NODE, (ch) => commands.downloadNodeVersion(major, ch));
export const updateNodeVersion = (major: string) =>
  withDownloadProgress(DOWNLOAD_IDS.NODE, (ch) => commands.updateNodeVersion(major, ch));
export const removeNodeVersion = (major: string) => commands.removeNodeVersion(major).then(unwrap);
export const getAvailableNodeVersions = () => commands.getAvailableNodeVersions().then(unwrap);

// Bun
export const getBunInfo = (checkUpdates: boolean | null = false) =>
  commands.getBunInfo(checkUpdates).then(unwrap);
export const installBun = () =>
  withDownloadProgress(DOWNLOAD_IDS.BUN, (ch) => commands.installBun(ch));
export const removeBun = () => commands.removeBun().then(unwrap);

// Caddy
export const startCaddy = () => commands.startCaddy().then(unwrap);
export const stopCaddy = () => commands.stopCaddy().then(unwrap);
export const reloadCaddy = () => commands.reloadCaddy().then(unwrap);
export const getCaddyStatus = () => commands.getCaddyStatus().then(unwrap);
export const getCaddyLogs = () => commands.getCaddyLogs();
export const reconcileProject = (projectId: string) =>
  commands.reconcileProject(projectId).then(unwrap);
export const reconcileAllProjects = () => commands.reconcileAllProjects().then(unwrap);

// Mode
export const getModeStatus = () => commands.getModeStatus().then(unwrap);
export const switchDevMode = (mode: DevMode) => commands.switchDevMode(mode).then(unwrap);
export const checkDockerAvailable = () => commands.checkDockerAvailable();

// Traefik
export const getTraefikLogs = () => commands.getTraefikLogs();

// Mailpit
export const getMailpitStatus = () => commands.getMailpitStatus().then(unwrap);
export const getMailpitLogs = () => commands.getMailpitLogs();
export const clearMailpitLogs = () => commands.clearMailpitLogs();

// Singleton services (Reverb, Garage, Typesense)
function createSingletonApi<TStatus>(service: {
  getStatus: () => Promise<Result<TStatus, AppError>>;
  install: (port: number | null, autoStart: boolean | null) => Promise<Result<TStatus, AppError>>;
  remove: () => Promise<Result<null, AppError>>;
  start: () => Promise<Result<null, AppError>>;
  stop: () => Promise<Result<null, AppError>>;
  updateConfig: (port: number, autoStart: boolean) => Promise<Result<null, AppError>>;
  getLogs: () => Promise<string[]>;
  clearLogs: () => Promise<void>;
  checkUpdate: () => Promise<Result<string | null, AppError>>;
  update: () => Promise<Result<TStatus, AppError>>;
  refreshMetadata: () => Promise<Result<null, AppError>>;
}) {
  return {
    getStatus: () => service.getStatus().then(unwrap),
    install: (port?: number, autoStart?: boolean) =>
      service.install(port ?? null, autoStart ?? null).then(unwrap),
    remove: () => service.remove().then(unwrap) as Promise<void>,
    start: () => service.start().then(unwrap) as Promise<void>,
    stop: () => service.stop().then(unwrap) as Promise<void>,
    updateConfig: (port: number, autoStart: boolean) =>
      service.updateConfig(port, autoStart).then(unwrap) as Promise<void>,
    getLogs: () => service.getLogs(),
    clearLogs: () => service.clearLogs(),
    checkUpdate: () => service.checkUpdate().then(unwrap),
    update: () => service.update().then(unwrap),
    refreshMetadata: () => service.refreshMetadata().then(unwrap) as Promise<void>,
  };
}

export const reverbApi = createSingletonApi<ReverbStatusResponse>({
  getStatus: commands.getReverbStatus,
  install: commands.installReverb,
  remove: commands.removeReverb,
  start: commands.startReverb,
  stop: commands.stopReverb,
  updateConfig: commands.updateReverbConfig,
  getLogs: commands.getReverbLogs,
  clearLogs: commands.clearReverbLogs,
  checkUpdate: commands.checkReverbUpdate,
  update: commands.updateReverb,
  refreshMetadata: commands.refreshReverbMetadata,
});

export const garageApi = createSingletonApi<GarageStatusResponse>({
  getStatus: commands.getGarageStatus,
  install: commands.installGarage,
  remove: commands.removeGarage,
  start: commands.startGarage,
  stop: commands.stopGarage,
  updateConfig: commands.updateGarageConfig,
  getLogs: commands.getGarageLogs,
  clearLogs: commands.clearGarageLogs,
  checkUpdate: commands.checkGarageUpdate,
  update: commands.updateGarage,
  refreshMetadata: commands.refreshGarageMetadata,
});

export const typesenseApi = createSingletonApi<TypesenseStatusResponse>({
  getStatus: commands.getTypesenseStatus,
  install: commands.installTypesense,
  remove: commands.removeTypesense,
  start: commands.startTypesense,
  stop: commands.stopTypesense,
  updateConfig: commands.updateTypesenseConfig,
  getLogs: commands.getTypesenseLogs,
  clearLogs: commands.clearTypesenseLogs,
  checkUpdate: commands.checkTypesenseUpdate,
  update: commands.updateTypesense,
  refreshMetadata: commands.refreshTypesenseMetadata,
});

// PKI
export const getPkiStatus = () => commands.getPkiStatus();
export const setupPki = () => commands.setupPki().then(unwrap);

// Post-onboarding
export const postOnboardingInit = () => commands.postOnboardingInit().then(unwrap);

// App
export const consumeInitialMinimize = () => commands.consumeInitialMinimize();

// Projects
export const listProjects = () => commands.listProjects().then(unwrap);
export const getProject = (id: string) => commands.getProject(id).then(unwrap);
export const updateProject = (id: string, phpVersion?: string, nodeVersion?: string) =>
  commands.updateProject(id, phpVersion ?? null, nodeVersion ?? null).then(unwrap);
export const deleteProject = (id: string) => commands.deleteProject(id).then(unwrap);
export const checkProjectNameAvailable = (watchedDirectoryId: string, projectName: string) =>
  commands.checkProjectNameAvailable(watchedDirectoryId, projectName).then(unwrap);

// Watched Directories
export const pickAndWatchDirectory = () => commands.pickAndWatchDirectory().then(unwrap);
export const listWatchedDirectories = () => commands.listWatchedDirectories().then(unwrap);
export const removeWatchedDirectory = (id: string) =>
  commands.removeWatchedDirectory(id).then(unwrap);

// IDE
export const detectInstalledIdes = () => commands.detectInstalledIdes();
export const openInIde = (ide: Ide, path: string) => commands.openInIde(ide, path).then(unwrap);

// Settings
export const getSettings = () => commands.getSettings().then(unwrap);
export const updateSettings = (updates: SettingsUpdate) =>
  commands.updateSettings(updates).then(unwrap);

// Identity
export const generateAgeKey = () => commands.generateAgeKey().then(unwrap);
export const importFromMnemonic = (mnemonic: string) =>
  commands.importFromMnemonic(mnemonic).then(unwrap);
export const hasAgeKey = () => commands.hasAgeKey().then(unwrap);
export const getAgePublicKey = () => commands.getAgePublicKey().then(unwrap);

// Blob
export const createUserBlob = (publicKey: string) =>
  commands.createUserBlob(publicKey).then(unwrap);
export const getUserBlob = () => commands.getUserBlob().then(unwrap);
export const updateUserBlob = (blob: UserBlob) => commands.updateUserBlob(blob).then(unwrap);
export const hasUserBlob = () => commands.hasUserBlob().then(unwrap);
export const importUserBlobFromFile = (filePath: string) =>
  commands.importUserBlobFromFile(filePath).then(unwrap);
export const pickBlobFile = () => commands.pickBlobFile().then(unwrap);
export const exportUserBlob = () => commands.exportUserBlob().then(unwrap);

// Teams
export const createTeam = (name: string, description: string | null) =>
  commands.createTeam(name, description).then(unwrap);
export const listTeams = () => commands.listTeams().then(unwrap);
export const getTeam = (id: string) => commands.getTeam(id).then(unwrap);
export const resolveCurrentTeam = () => commands.resolveCurrentTeam().then(unwrap);
export const selectTeam = (id: string) => commands.selectTeam(id).then(unwrap);
export const updateTeam = (id: string, name: string, description: string | null) =>
  commands.updateTeam(id, name, description).then(unwrap);
export const deleteTeam = (id: string) => commands.deleteTeam(id).then(unwrap);

// Team Members
export const removeMember = (teamId: string, publicKey: string) =>
  commands.removeMember(teamId, publicKey).then(unwrap);
export const updateMemberRole = (teamId: string, publicKey: string, role: string) =>
  commands.updateMemberRole(teamId, publicKey, role).then(unwrap);
export const updateMember = (
  teamId: string,
  currentPublicKey: string,
  newPublicKey: string,
  name: string,
  role: string,
) => commands.updateMember(teamId, currentPublicKey, newPublicKey, name, role).then(unwrap);

// Team Invitations
export const createInvitation = (teamId: string) => commands.createInvitation(teamId).then(unwrap);
export const confirmInvitation = (inviteId: string, code: string) =>
  commands.confirmInvitation(inviteId, code).then(unwrap);
export const cancelInvitation = (inviteId: string) =>
  commands.cancelInvitation(inviteId).then(unwrap);
export const joinTeam = (inviteCode: string, displayName: string) =>
  commands.joinTeam(inviteCode, displayName).then(unwrap);

// Team Sync
export const getSyncNodeId = () => commands.getSyncNodeId().then(unwrap);
export const getTeamSyncStatus = () => commands.getTeamSyncStatus().then(unwrap);

// Datastore Services
export const listServices = (checkUpdates: boolean | null = false) =>
  commands.listServices(checkUpdates).then(unwrap);
export const listDatabases = (checkUpdates: boolean | null = false) =>
  commands.listDatabases(checkUpdates).then(unwrap);
export const listCaches = (checkUpdates: boolean | null = false) =>
  commands.listCaches(checkUpdates).then(unwrap);
export const getAvailableServices = () => commands.getAvailableServices().then(unwrap);
export const refreshServicesMetadata = () => commands.refreshServicesMetadata().then(unwrap);
export const installService = (
  serviceType: ServiceType,
  major: string,
  port: number,
  autoStart: boolean,
) => commands.installService(serviceType, major, port, autoStart).then(unwrap);
export const updateService = (id: string) => commands.updateService(id).then(unwrap);
export const removeService = (id: string, deleteData: boolean) =>
  commands.removeService(id, deleteData).then(unwrap);
export const startService = (id: string) => commands.startService(id).then(unwrap);
export const stopService = (id: string) => commands.stopService(id).then(unwrap);
export const restartService = (id: string) => commands.restartService(id).then(unwrap);
export const updateServiceConfig = (id: string, port: number, autoStart: boolean) =>
  commands.updateServiceConfig(id, port, autoStart).then(unwrap);
export const suggestServicePort = (serviceType: ServiceType) =>
  commands.suggestServicePort(serviceType).then(unwrap);
export const validateServicePort = (port: number, excludeServiceId?: string) =>
  commands.validateServicePort(port, excludeServiceId ?? null).then(unwrap);
export const getServiceLogs = (id: string) => commands.getServiceLogs(id);
export const clearServiceLogs = (id: string) => commands.clearServiceLogs(id);
export const getDatastoreStartupErrors = () => commands.getDatastoreStartupErrors().then(unwrap);
export const clearDatastoreStartupError = (id: string) =>
  commands.clearDatastoreStartupError(id).then(unwrap);
export const getServiceCredentials = (id: string) =>
  commands.getServiceCredentials(id).then(unwrap);

// Cloudflared Tunnel
export const startQuickTunnel = (projectId: string) =>
  commands.startQuickTunnel(projectId).then(unwrap);
export const stopQuickTunnel = (projectId: string) =>
  commands.stopQuickTunnel(projectId).then(unwrap);
export const getTunnelStatus = (projectId: string) =>
  commands.getTunnelStatus(projectId).then(unwrap);
export const getAllTunnelStatuses = () => commands.getAllTunnelStatuses().then(unwrap);
export const setSharingPassword = (projectId: string, enabled: boolean) =>
  commands.setSharingPassword(projectId, enabled).then(unwrap);

// GitHub (personal token)
export const saveGitHubToken = (token: string) => commands.saveGithubToken(token).then(unwrap);
export const getGitHubToken = () => commands.getGithubToken().then(unwrap);
export const hasGitHubToken = () => commands.hasGithubToken().then(unwrap);
export const deleteGitHubToken = () => commands.deleteGithubToken().then(unwrap);

// Integrations
export const getProviders = () => commands.getProviders();
export const listIntegrations = () => commands.listIntegrations().then(unwrap);
export const addIntegration = (provider: IntegrationType, credentials: IntegrationCredentials) =>
  commands.addIntegration(provider, credentials).then(unwrap);
export const updateIntegration = (
  integrationId: string,
  provider: IntegrationType,
  credentials: IntegrationCredentials,
) => commands.updateIntegration(integrationId, provider, credentials).then(unwrap);
export const deleteIntegration = (integrationId: string, serverStrategy: ServerStrategy) =>
  commands.deleteIntegration(integrationId, serverStrategy).then(unwrap);
export const validateIntegrationCredentials = (
  provider: IntegrationType,
  credentials: IntegrationCredentials,
) => commands.validateIntegrationCredentials(provider, credentials).then(unwrap);
export const getProviderCapabilities = (provider: IntegrationType) =>
  commands.getProviderCapabilities(provider);
export const listVpsProviderTypes = () => commands.listVpsProviderTypes();

// Servers
export const listServers = () => commands.listServers().then(unwrap);
export const addCustomServer = (params: AddCustomServerParams) =>
  commands.addCustomServer(params).then(unwrap);
export const addProviderServer = (params: AddProviderServerParams) =>
  commands.addProviderServer(params).then(unwrap);
export const deleteServer = (serverId: string) => commands.deleteServer(serverId).then(unwrap);
export const listServerRegions = (integrationId: string) =>
  commands.listServerRegions(integrationId).then(unwrap);
export const listServerSizes = (integrationId: string) =>
  commands.listServerSizes(integrationId).then(unwrap);
export const getServersForIntegration = (integrationId: string) =>
  commands.getServersForIntegration(integrationId).then(unwrap);
