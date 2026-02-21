import { invoke } from "@tauri-apps/api/core";
import type {
  AvailableServiceVersion,
  BunInfo,
  CaddyStatusResponse,
  ComposerInfo,
  DevMode,
  DockerAvailability,
  GarageStatusResponse,
  IdeInfo,
  GeneratedIdentity,
  Integration,
  IntegrationCredentials,
  IntegrationType,
  CreatedInvitation,
  JoinTeamResult,
  MailpitStatusResponse,
  ModeStatus,
  NodeVersion,
  PhpConfig,
  PhpVersion,
  PortValidation,
  Project,
  ReverbStatusResponse,
  Server,
  ServerRegion,
  ServerSize,
  ServerStrategy,
  ServiceCredentials,
  ServiceVersionInfo,
  Settings,
  SettingsUpdate,
  Team,
  TeamMember,
  TeamRole,
  TunnelState,
  TypesenseStatusResponse,
  UserBlob,
  WatchedDirectory,
} from "@/types";

// PHP
export const listPhpVersions = (checkUpdates = false) =>
  invoke<PhpVersion[]>("list_php_versions", { checkUpdates });
export const getDefaultPhpVersion = () => invoke<string>("get_default_php_version");
export const setDefaultPhpVersion = (version: string) =>
  invoke("set_default_php_version", { version });

// PHP Download
export const downloadPhpVersion = (version: string) => invoke("download_php_version", { version });
export const updatePhpVersion = (version: string) => invoke("update_php_version", { version });
export const removePhpVersion = (version: string) => invoke("remove_php_version", { version });
export const getAvailablePhpVersions = () => invoke<string[]>("get_available_php_versions");

// PHP Config
export const getPhpConfig = (version: string) => invoke<PhpConfig>("get_php_config", { version });
export const updatePhpConfig = (version: string, config: PhpConfig) =>
  invoke("update_php_config", { version, config });
export const openPhpConfigDir = (version: string) => invoke("open_php_config_dir", { version });

// Composer
export const getComposerInfo = (checkUpdates = false) =>
  invoke<ComposerInfo>("get_composer_info", { checkUpdates });
export const updateComposer = () => invoke("update_composer");

// Node.js
export const listNodeVersions = (checkUpdates = false) =>
  invoke<NodeVersion[]>("list_node_versions", { checkUpdates });
export const getDefaultNodeVersion = () => invoke<string | null>("get_default_node_version");
export const setDefaultNodeVersion = (major: string) =>
  invoke("set_default_node_version", { major });
export const downloadNodeVersion = (major: string) => invoke("download_node_version", { major });
export const updateNodeVersion = (major: string) => invoke("update_node_version", { major });
export const removeNodeVersion = (major: string) => invoke("remove_node_version", { major });

// Bun
export const getBunInfo = (checkUpdates = false) =>
  invoke<BunInfo>("get_bun_info", { checkUpdates });
export const installBun = () => invoke("install_bun");
export const removeBun = () => invoke("remove_bun");

// Caddy
export const startCaddy = () => invoke("start_caddy");
export const stopCaddy = () => invoke("stop_caddy");
export const getCaddyStatus = () => invoke<CaddyStatusResponse>("get_caddy_status");
export const getCaddyLogs = () => invoke<string[]>("get_caddy_logs");

// Mode
export const getModeStatus = () => invoke<ModeStatus>("get_mode_status");
export const switchDevMode = (mode: DevMode) => invoke("switch_dev_mode", { mode });
export const checkDockerAvailable = () => invoke<DockerAvailability>("check_docker_available");

// Traefik
export const getTraefikLogs = () => invoke<string[]>("get_traefik_logs");

// Mailpit
export const getMailpitStatus = () => invoke<MailpitStatusResponse>("get_mailpit_status");
export const getMailpitLogs = () => invoke<string[]>("get_mailpit_logs");
export const clearMailpitLogs = () => invoke("clear_mailpit_logs");

// Reverb
export const getReverbStatus = () => invoke<ReverbStatusResponse>("get_reverb_status");
export const installReverb = (port?: number, autoStart?: boolean) =>
  invoke<ReverbStatusResponse>("install_reverb", { port, autoStart });
export const removeReverb = () => invoke<void>("remove_reverb");
export const startReverb = () => invoke<void>("start_reverb");
export const stopReverb = () => invoke<void>("stop_reverb");
export const updateReverbConfig = (port: number, autoStart: boolean) =>
  invoke<void>("update_reverb_config", { port, autoStart });
export const getReverbLogs = () => invoke<string[]>("get_reverb_logs");
export const clearReverbLogs = () => invoke<void>("clear_reverb_logs");
export const checkReverbUpdate = () => invoke<string | null>("check_reverb_update");
export const updateReverb = () => invoke<ReverbStatusResponse>("update_reverb");
export const refreshReverbMetadata = () => invoke("refresh_reverb_metadata");

// Garage
export const getGarageStatus = () => invoke<GarageStatusResponse>("get_garage_status");
export const installGarage = (s3Port?: number, autoStart?: boolean) =>
  invoke<GarageStatusResponse>("install_garage", { s3Port, autoStart });
export const removeGarage = () => invoke<void>("remove_garage");
export const startGarage = () => invoke<void>("start_garage");
export const stopGarage = () => invoke<void>("stop_garage");
export const updateGarageConfig = (s3Port: number, autoStart: boolean) =>
  invoke<void>("update_garage_config", { s3Port, autoStart });
export const getGarageLogs = () => invoke<string[]>("get_garage_logs");
export const clearGarageLogs = () => invoke<void>("clear_garage_logs");
export const checkGarageUpdate = () => invoke<string | null>("check_garage_update");
export const updateGarage = () => invoke<GarageStatusResponse>("update_garage");
export const refreshGarageMetadata = () => invoke("refresh_garage_metadata");

// Typesense
export const getTypesenseStatus = () => invoke<TypesenseStatusResponse>("get_typesense_status");
export const installTypesense = (port?: number, autoStart?: boolean) =>
  invoke<TypesenseStatusResponse>("install_typesense", { port, autoStart });
export const removeTypesense = () => invoke<void>("remove_typesense");
export const startTypesense = () => invoke<void>("start_typesense");
export const stopTypesense = () => invoke<void>("stop_typesense");
export const updateTypesenseConfig = (port: number, autoStart: boolean) =>
  invoke<void>("update_typesense_config", { port, autoStart });
export const getTypesenseLogs = () => invoke<string[]>("get_typesense_logs");
export const clearTypesenseLogs = () => invoke<void>("clear_typesense_logs");
export const checkTypesenseUpdate = () => invoke<string | null>("check_typesense_update");
export const updateTypesense = () => invoke<TypesenseStatusResponse>("update_typesense");
export const refreshTypesenseMetadata = () => invoke("refresh_typesense_metadata");

// PKI
export type PkiStatus =
  | { status: "Ready" }
  | { status: "MissingCertutil"; install_command: string }
  | { status: "NeedsInstallation" };

export const getPkiStatus = () => invoke<PkiStatus>("get_pki_status");
export const setupPki = () => invoke("setup_pki");

// Post-onboarding
export const postOnboardingInit = () => invoke("post_onboarding_init");

// Projects
export const listProjects = () => invoke<Project[]>("list_projects");
export const getProject = (id: string) => invoke<Project>("get_project", { id });
export const updateProject = (id: string, phpVersion?: string, nodeVersion?: string) =>
  invoke<Project>("update_project", { id, phpVersion, nodeVersion });
export const deleteProject = (id: string) => invoke("delete_project", { id });
export const checkProjectNameAvailable = (watchedDirectoryId: string, projectName: string) =>
  invoke<boolean>("check_project_name_available", { watchedDirectoryId, projectName });

// Watched Directories
export const pickAndWatchDirectory = () => invoke<WatchedDirectory>("pick_and_watch_directory");
export const listWatchedDirectories = () => invoke<WatchedDirectory[]>("list_watched_directories");
export const removeWatchedDirectory = (id: string) => invoke("remove_watched_directory", { id });

// IDE
export const detectInstalledIdes = () => invoke<IdeInfo[]>("detect_installed_ides");
export const openInIde = (ide: string, path: string) => invoke("open_in_ide", { ide, path });

// Settings
export const getSettings = () => invoke<Settings>("get_settings");
export const updateSettings = (updates: SettingsUpdate) =>
  invoke<Settings>("update_settings", { updates });

// Identity
export const generateAgeKey = () => invoke<GeneratedIdentity>("generate_age_key");
export const importFromMnemonic = (mnemonic: string) =>
  invoke<string>("import_from_mnemonic", { mnemonic });
export const hasAgeKey = () => invoke<boolean>("has_age_key");
export const getAgePublicKey = () => invoke<string | null>("get_age_public_key");

// Blob
export const createUserBlob = (publicKey: string) =>
  invoke<void>("create_user_blob", { publicKey });
export const getUserBlob = () => invoke<UserBlob>("get_user_blob");
export const hasUserBlob = () => invoke<boolean>("has_user_blob");
export const importUserBlobFromFile = (filePath: string) =>
  invoke<UserBlob>("import_user_blob_from_file", { filePath });
export const pickBlobFile = () => invoke<string | null>("pick_blob_file");
export const exportUserBlob = () => invoke<string | null>("export_user_blob");

// Teams
export const createTeam = (name: string, description: string) =>
  invoke<Team>("create_team", { name, description });
export const listTeams = () => invoke<Team[]>("list_teams");
export const getTeam = (id: string) => invoke<Team>("get_team", { id });
export const resolveCurrentTeam = () => invoke<Team | null>("resolve_current_team");
export const selectTeam = (id: string) => invoke<void>("select_team", { id });
export const updateTeam = (id: string, name: string, description: string) =>
  invoke<Team>("update_team", { id, name, description });
export const deleteTeam = (id: string) => invoke<void>("delete_team", { id });

// Team Members
export const removeMember = (teamId: string, publicKey: string) =>
  invoke<void>("remove_member", { teamId, publicKey });
export const updateMemberRole = (teamId: string, publicKey: string, role: TeamRole) =>
  invoke<TeamMember>("update_member_role", { teamId, publicKey, role });
export const updateMember = (
  teamId: string,
  currentPublicKey: string,
  newPublicKey: string,
  name: string,
  role: TeamRole,
) => invoke<TeamMember>("update_member", { teamId, currentPublicKey, newPublicKey, name, role });

// Team Invitations
export const createInvitation = (teamId: string) =>
  invoke<CreatedInvitation>("create_invitation", { teamId });
export const confirmInvitation = (inviteId: string, code: string) =>
  invoke<TeamMember>("confirm_invitation", { inviteId, code });
export const cancelInvitation = (inviteId: string) =>
  invoke<void>("cancel_invitation", { inviteId });
export const joinTeam = (inviteCode: string, displayName: string) =>
  invoke<JoinTeamResult>("join_team", { inviteCode, displayName });

// Team Sync
export const getSyncNodeId = () => invoke<string | null>("get_sync_node_id");
export const getTeamSyncStatus = () => invoke<number>("get_team_sync_status");

// Datastore Services
export const listDatabases = (checkUpdates = false) =>
  invoke<ServiceVersionInfo[]>("list_databases", { checkUpdates });
export const listCaches = (checkUpdates = false) =>
  invoke<ServiceVersionInfo[]>("list_caches", { checkUpdates });
export const getAvailableServices = () =>
  invoke<AvailableServiceVersion[]>("get_available_services");
export const installService = (
  serviceType: string,
  major: string,
  port: number,
  autoStart: boolean,
) => invoke<ServiceVersionInfo>("install_service", { serviceType, major, port, autoStart });
export const updateService = (id: string) => invoke<ServiceVersionInfo>("update_service", { id });
export const removeService = (id: string, deleteData: boolean) =>
  invoke("remove_service", { id, deleteData });
export const startService = (id: string) => invoke("start_service", { id });
export const stopService = (id: string) => invoke("stop_service", { id });
export const updateServiceConfig = (id: string, port: number, autoStart: boolean) =>
  invoke("update_service_config", { id, port, autoStart });
export const suggestServicePort = (serviceType: string) =>
  invoke<number>("suggest_service_port", { serviceType });
export const validateServicePort = (port: number, excludeServiceId?: string) =>
  invoke<PortValidation>("validate_service_port", { port, excludeServiceId });
export const getServiceLogs = (id: string) => invoke<string[]>("get_service_logs", { id });
export const clearServiceLogs = (id: string) => invoke("clear_service_logs", { id });
export const getDatastoreStartupErrors = () =>
  invoke<Record<string, unknown>>("get_datastore_startup_errors");
export const clearDatastoreStartupError = (id: string) =>
  invoke("clear_datastore_startup_error", { id });
export const getServiceCredentials = (id: string) =>
  invoke<ServiceCredentials>("get_service_credentials", { id });

// Cloudflared Tunnel
export const startQuickTunnel = (projectId: string) =>
  invoke<string>("start_quick_tunnel", { projectId });
export const stopQuickTunnel = (projectId: string) => invoke("stop_quick_tunnel", { projectId });
export const getAllTunnelStatuses = () =>
  invoke<Record<string, TunnelState>>("get_all_tunnel_statuses");
export const setSharingPassword = (projectId: string, enabled: boolean) =>
  invoke("set_sharing_password", { projectId, enabled });

// GitHub (personal token)
export const saveGitHubToken = (token: string) => invoke<void>("save_github_token", { token });
export const hasGitHubToken = () => invoke<boolean>("has_github_token");
export const deleteGitHubToken = () => invoke<void>("delete_github_token");

// Integrations
export const listIntegrations = () => invoke<Integration[]>("list_integrations");
export const addIntegration = (provider: IntegrationType, credentials: IntegrationCredentials) =>
  invoke<Integration>("add_integration", { provider, credentials });
export const updateIntegration = (
  integrationId: string,
  provider: IntegrationType,
  credentials: IntegrationCredentials,
) => invoke<Integration>("update_integration", { integrationId, provider, credentials });
export const deleteIntegration = (integrationId: string, serverStrategy: ServerStrategy) =>
  invoke<void>("delete_integration", { integrationId, serverStrategy });
export const validateIntegrationCredentials = (
  provider: IntegrationType,
  credentials: IntegrationCredentials,
) => invoke<void>("validate_integration_credentials", { provider, credentials });

// Servers
export const listServers = () => invoke<Server[]>("list_servers");
export const addCustomServer = (params: {
  name: string;
  ip: string;
  username?: string;
  port?: number;
  password?: string;
  sudoPassword?: string;
}) => invoke<Server>("add_custom_server", { params });
export const addProviderServer = (params: {
  name: string;
  integrationId: string;
  regionSlug: string;
  sizeSlug: string;
}) => invoke<Server>("add_provider_server", { params });
export const deleteServer = (serverId: string) => invoke<void>("delete_server", { serverId });
export const listServerRegions = (integrationId: string) =>
  invoke<ServerRegion[]>("list_server_regions", { integrationId });
export const listServerSizes = (integrationId: string) =>
  invoke<ServerSize[]>("list_server_sizes", { integrationId });
export const getServersForIntegration = (integrationId: string) =>
  invoke<Server[]>("get_servers_for_integration", { integrationId });
