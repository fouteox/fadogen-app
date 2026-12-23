import { commands } from "@/bindings";
import type { AppError, CompilerLanguage, RustAction, ServiceType, VpComponent } from "@/bindings";
import type {
  AddCustomServerParams,
  AddProviderServerParams,
  CreateLaravelProjectRequest,
  CreateSymfonyProjectRequest,
  DevMode,
  GarageStatusResponse,
  Ide,
  IntegrationCredentials,
  IntegrationType,
  ManualProcess,
  PhpConfig,
  Result,
  ReverbStatusResponse,
  ServerStrategy,
  SettingsUpdate,
  TeamRole,
  TypesenseStatusResponse,
} from "@/types";

/**
 * Unwraps a tauri-specta Result, throwing the error if it failed.
 * This preserves the existing throw-based contract that React Query expects.
 */
function unwrap<T, E>(result: Result<T, E>): T {
  if (result.status === "ok") return result.data;
  throw result.error;
}

// PHP
export const listPhpVersions = (checkUpdates: boolean | null = false) =>
  commands.listPhpVersions(checkUpdates).then(unwrap);
export const setDefaultPhpVersion = (version: string) =>
  commands.setDefaultPhpVersion(version).then(unwrap);

// PHP Download
export const downloadPhpVersion = (version: string) =>
  commands.downloadPhpVersion(version).then(unwrap);
export const updatePhpVersion = (version: string) =>
  commands.updatePhpVersion(version).then(unwrap);
export const removePhpVersion = (version: string) =>
  commands.removePhpVersion(version).then(unwrap);

// PHP Config
export const getPhpConfig = (version: string) => commands.getPhpConfig(version).then(unwrap);
export const updatePhpConfig = (version: string, config: PhpConfig) =>
  commands.updatePhpConfig(version, config).then(unwrap);
export const openPhpConfigDir = (version: string) =>
  commands.openPhpConfigDir(version).then(unwrap);

// Shell integration
export const getShellWarnings = () => commands.getShellWarnings().then(unwrap);
export const dismissUncoveredShell = () => commands.dismissUncoveredShell().then(unwrap);

// Composer
export const getComposerInfo = (checkUpdates: boolean | null = false) =>
  commands.getComposerInfo(checkUpdates).then(unwrap);
export const updateComposer = () => commands.updateComposer().then(unwrap);

// Vite+ (vp), Node.js and package-manager version management
export const installVp = () => commands.installVp().then(unwrap);
export const upgradeVp = () => commands.upgradeVp().then(unwrap);
export const removeVp = () => commands.removeVp().then(unwrap);
export const getVpStatus = () => commands.getVpStatus().then(unwrap);
export const checkVpUpdate = () => commands.checkVpUpdate().then(unwrap);
export const vpEnvList = () => commands.vpEnvList().then(unwrap);
export const vpEnvListRemote = () => commands.vpEnvListRemote().then(unwrap);
export const vpEnvInstall = (component: VpComponent, version: string) =>
  commands.vpEnvInstall(component, version).then(unwrap);
export const vpEnvUninstall = (component: VpComponent, version: string) =>
  commands.vpEnvUninstall(component, version).then(unwrap);
export const vpEnvUpdate = (component: VpComponent, from: string, to: string) =>
  commands.vpEnvUpdate(component, from, to).then(unwrap);
export const vpEnvDefault = (component: VpComponent, version: string) =>
  commands.vpEnvDefault(component, version).then(unwrap);
export const vpEnvUnsetDefault = (component: VpComponent) =>
  commands.vpEnvUnsetDefault(component).then(unwrap);
export const vpEnvPin = (version: string, projectPath: string) =>
  commands.vpEnvPin(version, projectPath).then(unwrap);

// Caddy
export const startCaddy = () => commands.startCaddy().then(unwrap);
export const stopCaddy = () => commands.stopCaddy().then(unwrap);
export const getCaddyStatus = () => commands.getCaddyStatus().then(unwrap);
export const getCaddyLogs = () => commands.getCaddyLogs();

// Mode
export const getModeStatus = () => commands.getModeStatus().then(unwrap);
export const planNativeSwitch = (projectId: string) =>
  commands.planNativeSwitch(projectId).then(unwrap);
export const getNativeBuilds = () => commands.getNativeBuilds().then(unwrap);
export const setProjectMode = (projectId: string, mode: DevMode, planAccepted = false) =>
  commands.setProjectMode(projectId, mode, planAccepted).then(unwrap);
export const reconcileContainers = () => commands.reconcileContainers().then(unwrap);
export const getUnitLogs = (service: string) => commands.getUnitLogs(service).then(unwrap);
export const getProjectContainerState = (projectId: string) =>
  commands.getProjectContainerState(projectId).then(unwrap);
export const setProjectContainerState = (projectId: string, enabled: boolean) =>
  commands.setProjectContainerState(projectId, enabled).then(unwrap);
export const copyProjectDataIntoPod = (projectId: string) =>
  commands.copyProjectDataIntoPod(projectId).then(unwrap);
export const keepProjectPodData = (projectId: string) =>
  commands.keepProjectPodData(projectId).then(unwrap);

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

export const garageApi = {
  ...createSingletonApi<GarageStatusResponse>({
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
  }),
  getCredentials: () => commands.getGarageCredentials().then(unwrap),
  createBucket: (name: string) => commands.createGarageBucket(name).then(unwrap),
};

export const typesenseApi = {
  ...createSingletonApi<TypesenseStatusResponse>({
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
  }),
  getCredentials: () => commands.getTypesenseCredentials().then(unwrap),
};

// PKI
export const getPkiStatus = () => commands.getPkiStatus();
export const setupPki = () => commands.setupPki().then(unwrap);

// Post-onboarding
export const postOnboardingInit = () => commands.postOnboardingInit().then(unwrap);

// Projects
export const createLaravelCliProject = (
  request: Parameters<typeof commands.createLaravelCliProject>[0],
) => commands.createLaravelCliProject(request).then(unwrap);
export const createLaravelProject = (request: CreateLaravelProjectRequest) =>
  commands.createLaravelProject(request).then(unwrap);
export const createSymfonyProject = (request: CreateSymfonyProjectRequest) =>
  commands.createSymfonyProject(request).then(unwrap);
export const listProjects = () => commands.listProjects().then(unwrap);
export const getProject = (id: string) => commands.getProject(id).then(unwrap);
export const updateProject = (id: string, phpVersion?: string) =>
  commands.updateProject(id, phpVersion ?? null).then(unwrap);
export const projectActivity = () => commands.projectActivity();
export const manualProcesses = (id: string) => commands.manualProcesses(id).then(unwrap);
export const saveProjectProcess = (id: string, previous: string | null, process: ManualProcess) =>
  commands.saveProjectProcess(id, previous, process).then(unwrap);
export const removeProjectProcess = (id: string, name: string) =>
  commands.removeProjectProcess(id, name).then(unwrap);
export const projectProxyNotice = (id: string) => commands.projectProxyNotice(id).then(unwrap);
export const projectProcesses = (id: string) => commands.projectProcesses(id);
export const changeProcess = (id: string, start: boolean, name: string | null) =>
  (start ? commands.startProjectProcesses(id, name) : commands.stopProjectProcesses(id, name)).then(
    unwrap,
  );
export const prepareLaravelCli = (id: string) => commands.prepareLaravelCli(id).then(unwrap);
export const getCompiler = (language: CompilerLanguage) =>
  commands.getCompiler(language).then(unwrap);
export const prepareProjectGo = (id: string) => commands.prepareProjectGo(id).then(unwrap);
export const prepareProjectRust = (id: string, action: RustAction) =>
  commands.prepareProjectRust(id, action).then(unwrap);
export const detectProjectServer = (id: string) => commands.detectProjectServer(id).then(unwrap);
export const setProjectOctane = (id: string, octane: boolean) =>
  commands.setProjectOctane(id, octane).then(unwrap);
export const getNativeOctaneState = (id: string) => commands.getNativeOctaneState(id).then(unwrap);
export const restartNativeOctaneServer = (id: string) =>
  commands.restartNativeOctaneServer(id).then(unwrap);
export const acknowledgeProjectModeNotice = (id: string) =>
  commands.acknowledgeProjectModeNotice(id).then(unwrap);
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
// Team Members
export const removeMember = (teamId: string, publicKey: string) =>
  commands.removeMember(teamId, publicKey).then(unwrap);
export const updateMemberRole = (teamId: string, publicKey: string, role: TeamRole) =>
  commands.updateMemberRole(teamId, publicKey, role).then(unwrap);
export const updateMember = (teamId: string, publicKey: string, name: string, role: TeamRole) =>
  commands.updateMember(teamId, publicKey, name, role).then(unwrap);
export const acknowledgeCredentialRotation = (teamId: string) =>
  commands.acknowledgeCredentialRotation(teamId).then(unwrap);

// Team Invitations
export const createInvitation = (teamId: string) => commands.createInvitation(teamId).then(unwrap);
export const confirmInvitation = (inviteId: string, code: string) =>
  commands.confirmInvitation(inviteId, code).then(unwrap);
export const cancelInvitation = (inviteId: string) =>
  commands.cancelInvitation(inviteId).then(unwrap);
export const joinTeam = (inviteCode: string, displayName: string) =>
  commands.joinTeam(inviteCode, displayName).then(unwrap);
export const confirmJoin = (offerId: string) => commands.confirmJoin(offerId).then(unwrap);

// Datastore Services
export const listDatabases = (checkUpdates: boolean | null = false) =>
  commands.listDatabases(checkUpdates).then(unwrap);
export const listCaches = (checkUpdates: boolean | null = false) =>
  commands.listCaches(checkUpdates).then(unwrap);
export const getAvailableServices = () => commands.getAvailableServices().then(unwrap);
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
export const localViteAssets = (projectId: string) =>
  commands.localViteAssets(projectId).then(unwrap);
export const startQuickTunnel = (projectId: string, build: boolean) =>
  commands.startQuickTunnel(projectId, build).then(unwrap);
export const stopQuickTunnel = (projectId: string) =>
  commands.stopQuickTunnel(projectId).then(unwrap);
export const getAllTunnelStatuses = () => commands.getAllTunnelStatuses().then(unwrap);
export const setSharingPassword = (projectId: string, enabled: boolean) =>
  commands.setSharingPassword(projectId, enabled).then(unwrap);

// GitHub (personal token)
export const saveGitHubToken = (token: string) => commands.saveGithubToken(token).then(unwrap);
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
export const getProviderCapabilities = (provider: IntegrationType) =>
  commands.getProviderCapabilities(provider);
export const listVpsProviderTypes = () => commands.listVpsProviderTypes();

// Servers
export const listServers = () => commands.listServers().then(unwrap);
export const addCustomServer = (params: AddCustomServerParams) =>
  commands.addCustomServer(params).then(unwrap);
export const listSshAgentIdentities = () => commands.listSshAgentIdentities().then(unwrap);
export const addProviderServer = (params: AddProviderServerParams) =>
  commands.addProviderServer(params).then(unwrap);
export const refreshServerIp = (serverId: string) =>
  commands.refreshServerIp(serverId).then(unwrap);
export const renameServer = (serverId: string, name: string) =>
  commands.renameServer(serverId, name).then(unwrap);
export const deleteServer = (serverId: string) => commands.deleteServer(serverId).then(unwrap);
export const provisionServer = (serverId: string) =>
  commands.provisionServer(serverId).then(unwrap);
export const cancelProvisioning = (serverId: string) =>
  commands.cancelProvisioning(serverId).then(unwrap);
export const retryServerRotation = (serverId: string) =>
  commands.retryServerRotation(serverId).then(unwrap);
export const listServerRegions = (integrationId: string) =>
  commands.listServerRegions(integrationId).then(unwrap);
export const listServerSizes = (integrationId: string) =>
  commands.listServerSizes(integrationId).then(unwrap);
export const getServersForIntegration = (integrationId: string) =>
  commands.getServersForIntegration(integrationId).then(unwrap);
export const listCloudflareZones = (integrationId: string) =>
  commands.listCloudflareZones(integrationId).then(unwrap);

// Exposed, secret-free HTTP deployments.
export const listHttpSites = (serverId: string) => commands.listHttpSites(serverId).then(unwrap);
export const prepareProductionProxy = (serverId: string, image: string) =>
  commands.prepareProductionProxy(serverId, image).then(unwrap);
export const linkHttpSite = (
  serverId: string,
  site: import("@/types").SiteRequest,
  environment: import("@/bindings").DeploymentEnvironment,
  dns01: boolean,
) => commands.linkHttpSite(serverId, site, environment, dns01).then(unwrap);
export const deployHttpSite = (
  serverId: string,
  siteId: string,
  image: string,
  statelessConfirmed: boolean,
) => commands.deployHttpSite(serverId, siteId, image, statelessConfirmed).then(unwrap);
export const rollbackHttpSite = (serverId: string, siteId: string) =>
  commands.rollbackHttpSite(serverId, siteId).then(unwrap);
export const removeHttpSite = (serverId: string, siteId: string) =>
  commands.removeHttpSite(serverId, siteId).then(unwrap);
export const generateSiteWorkflow = (serverId: string, siteId: string) =>
  commands.generateSiteWorkflow(serverId, siteId).then(unwrap);
export const configureSiteDeploymentKey = (serverId: string, siteId: string, publicKey: string) =>
  commands.configureSiteDeploymentKey(serverId, siteId, publicKey).then(unwrap);

export const exportSiteWorkflow = (serverId: string, siteId: string) =>
  commands.exportSiteWorkflow(serverId, siteId).then(unwrap);
