import { invoke } from "@tauri-apps/api/core";
import type {
  AvailableServiceVersion,
  BlobMetadata,
  BlobSyncUpdate,
  BunInfo,
  CaddyStatusResponse,
  ComposerInfo,
  DevMode,
  DockerAvailability,
  GarageStatusResponse,
  IdeInfo,
  KeyPair,
  MailpitStatusResponse,
  ModeStatus,
  NodeVersion,
  PhpConfig,
  PhpVersion,
  PortValidation,
  Project,
  ReverbStatusResponse,
  ServiceCredentials,
  ServiceVersionInfo,
  Settings,
  SettingsUpdate,
  Team,
  TeamMember,
  TeamRole,
  TunnelState,
  TunnelStatusResponse,
  TypesenseStatusResponse,
  UserBlob,
  WatchedDirectory,
} from "@/types";

// PHP
export const listPhpVersions = (checkUpdates = false) =>
  invoke<PhpVersion[]>("list_php_versions", { checkUpdates });
export const getDefaultPhpVersion = () =>
  invoke<string>("get_default_php_version");
export const setDefaultPhpVersion = (version: string) =>
  invoke("set_default_php_version", { version });

// PHP Download
export const downloadPhpVersion = (version: string) =>
  invoke("download_php_version", { version });
export const updatePhpVersion = (version: string) =>
  invoke("update_php_version", { version });
export const removePhpVersion = (version: string) =>
  invoke("remove_php_version", { version });
export const getAvailablePhpVersions = () =>
  invoke<string[]>("get_available_php_versions");

// PHP Config
export const getPhpConfig = (version: string) =>
  invoke<PhpConfig>("get_php_config", { version });
export const updatePhpConfig = (version: string, config: PhpConfig) =>
  invoke("update_php_config", { version, config });
export const openPhpConfigDir = (version: string) =>
  invoke("open_php_config_dir", { version });

// Composer
export const getComposerInfo = (checkUpdates = false) =>
  invoke<ComposerInfo>("get_composer_info", { checkUpdates });
export const updateComposer = () => invoke("update_composer");

// Node.js
export const listNodeVersions = (checkUpdates = false) =>
  invoke<NodeVersion[]>("list_node_versions", { checkUpdates });
export const getDefaultNodeVersion = () =>
  invoke<string | null>("get_default_node_version");
export const setDefaultNodeVersion = (major: string) =>
  invoke("set_default_node_version", { major });
export const downloadNodeVersion = (major: string) =>
  invoke("download_node_version", { major });
export const updateNodeVersion = (major: string) =>
  invoke("update_node_version", { major });
export const removeNodeVersion = (major: string) =>
  invoke("remove_node_version", { major });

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
export const removeReverb = () => invoke("remove_reverb");
export const startReverb = () => invoke("start_reverb");
export const stopReverb = () => invoke("stop_reverb");
export const updateReverbConfig = (port: number, autoStart: boolean) =>
  invoke("update_reverb_config", { port, autoStart });
export const getReverbLogs = () => invoke<string[]>("get_reverb_logs");
export const clearReverbLogs = () => invoke("clear_reverb_logs");
export const checkReverbUpdate = () => invoke<string | null>("check_reverb_update");
export const updateReverb = () => invoke<ReverbStatusResponse>("update_reverb");
export const refreshReverbMetadata = () => invoke("refresh_reverb_metadata");

// Garage
export const getGarageStatus = () => invoke<GarageStatusResponse>("get_garage_status");
export const installGarage = (s3Port?: number, autoStart?: boolean) =>
  invoke<GarageStatusResponse>("install_garage", { s3Port, autoStart });
export const removeGarage = () => invoke("remove_garage");
export const startGarage = () => invoke("start_garage");
export const stopGarage = () => invoke("stop_garage");
export const updateGarageConfig = (s3Port: number, autoStart: boolean) =>
  invoke("update_garage_config", { s3Port, autoStart });
export const getGarageLogs = () => invoke<string[]>("get_garage_logs");
export const clearGarageLogs = () => invoke("clear_garage_logs");
export const checkGarageUpdate = () => invoke<string | null>("check_garage_update");
export const updateGarage = () => invoke<GarageStatusResponse>("update_garage");
export const refreshGarageMetadata = () => invoke("refresh_garage_metadata");

// Typesense
export const getTypesenseStatus = () => invoke<TypesenseStatusResponse>("get_typesense_status");
export const installTypesense = (port?: number, autoStart?: boolean) =>
  invoke<TypesenseStatusResponse>("install_typesense", { port, autoStart });
export const removeTypesense = () => invoke("remove_typesense");
export const startTypesense = () => invoke("start_typesense");
export const stopTypesense = () => invoke("stop_typesense");
export const updateTypesenseConfig = (port: number, autoStart: boolean) =>
  invoke("update_typesense_config", { port, autoStart });
export const getTypesenseLogs = () => invoke<string[]>("get_typesense_logs");
export const clearTypesenseLogs = () => invoke("clear_typesense_logs");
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

// Projects
export const listProjects = () => invoke<Project[]>("list_projects");
export const getProject = (id: string) => invoke<Project>("get_project", { id });
export const updateProject = (id: string, phpVersion?: string, nodeVersion?: string) =>
  invoke<Project>("update_project", { id, phpVersion, nodeVersion });
export const deleteProject = (id: string) => invoke("delete_project", { id });
export const checkProjectNameAvailable = (watchedDirectoryId: string, projectName: string) =>
  invoke<boolean>("check_project_name_available", { watchedDirectoryId, projectName });

// Watched Directories
export const pickAndWatchDirectory = () =>
  invoke<WatchedDirectory>("pick_and_watch_directory");
export const listWatchedDirectories = () =>
  invoke<WatchedDirectory[]>("list_watched_directories");
export const removeWatchedDirectory = (id: string) =>
  invoke("remove_watched_directory", { id });

// IDE
export const detectInstalledIdes = () => invoke<IdeInfo[]>("detect_installed_ides");
export const openInIde = (ide: string, path: string) =>
  invoke("open_in_ide", { ide, path });

// Settings
export const getSettings = () => invoke<Settings>("get_settings");
export const updateSettings = (updates: SettingsUpdate) =>
  invoke<Settings>("update_settings", { updates });

// Identity
export const generateAgeKey = () => invoke<KeyPair>("generate_age_key");
export const importAgeKey = (privateKey: string) =>
  invoke<string>("import_age_key", { privateKey });
export const hasAgeKey = () => invoke<boolean>("has_age_key");
export const getAgePublicKey = () => invoke<string | null>("get_age_public_key");

// Blob
export const createUserBlob = (publicKey: string, userName: string) =>
  invoke<void>("create_user_blob", { publicKey, userName });
export const getUserBlob = () => invoke<UserBlob>("get_user_blob");
export const hasUserBlob = () => invoke<boolean>("has_user_blob");
export const importUserBlobFromUrl = (url: string, userName?: string) =>
  invoke<UserBlob>("import_user_blob_from_url", { url, userName });
export const importUserBlobFromFile = (filePath: string, userName?: string) =>
  invoke<UserBlob>("import_user_blob_from_file", { filePath, userName });
export const pickBlobFile = () => invoke<string | null>("pick_blob_file");
export const exportUserBlob = () => invoke<string | null>("export_user_blob");

// Blob Sync
export const getBlobSyncStatus = () =>
  invoke<BlobMetadata>("get_blob_sync_status");
export const setBlobSyncUrl = (url: string | null) =>
  invoke<BlobMetadata>("set_blob_sync_url", { url });
export const updateBlobSyncMetadata = (update: BlobSyncUpdate) =>
  invoke<BlobMetadata>("update_blob_sync_metadata", { update });

// Teams
export const createTeam = (
  name: string,
  description: string | null,
  creatorName?: string | null
) => invoke<Team>("create_team", { name, description, creatorName });
export const listTeams = () => invoke<Team[]>("list_teams");
export const getTeam = (id: string) => invoke<Team>("get_team", { id });
export const updateTeam = (
  id: string,
  name: string,
  description: string | null
) => invoke<Team>("update_team", { id, name, description });
export const deleteTeam = (id: string) => invoke<void>("delete_team", { id });
export const joinTeam = (repoUrl: string) => invoke<Team>("join_team", { repoUrl });
export const syncTeam = (id: string) => invoke<Team>("sync_team", { id });
export const exportTeamBlob = (id: string) =>
  invoke<string | null>("export_team_blob", { id });
export const pickAndJoinTeamFromFile = () =>
  invoke<Team | null>("pick_and_join_team_from_file");

// Team Members
export const addMember = (teamId: string, publicKey: string, name: string, role: TeamRole) =>
  invoke<TeamMember>("add_member", { teamId, publicKey, name, role });
export const removeMember = (teamId: string, publicKey: string) =>
  invoke<void>("remove_member", { teamId, publicKey });
export const updateMemberRole = (teamId: string, publicKey: string, role: TeamRole) =>
  invoke<TeamMember>("update_member_role", { teamId, publicKey, role });
export const updateMember = (
  teamId: string,
  currentPublicKey: string,
  newPublicKey: string,
  name: string,
  role: TeamRole
) =>
  invoke<TeamMember>("update_member", { teamId, currentPublicKey, newPublicKey, name, role });

// Datastore Services
export const listDatabases = (checkUpdates = false) =>
  invoke<ServiceVersionInfo[]>("list_databases", { checkUpdates });
export const listCaches = (checkUpdates = false) =>
  invoke<ServiceVersionInfo[]>("list_caches", { checkUpdates });
export const getAvailableServices = () =>
  invoke<AvailableServiceVersion[]>("get_available_services");
export const installService = (serviceType: string, major: string, port: number, autoStart: boolean) =>
  invoke<ServiceVersionInfo>("install_service", { serviceType, major, port, autoStart });
export const updateService = (id: string) =>
  invoke<ServiceVersionInfo>("update_service", { id });
export const removeService = (id: string, deleteData: boolean) =>
  invoke("remove_service", { id, deleteData });
export const startService = (id: string) =>
  invoke("start_service", { id });
export const stopService = (id: string) =>
  invoke("stop_service", { id });
export const updateServiceConfig = (id: string, port: number, autoStart: boolean) =>
  invoke("update_service_config", { id, port, autoStart });
export const suggestServicePort = (serviceType: string) =>
  invoke<number>("suggest_service_port", { serviceType });
export const validateServicePort = (port: number, excludeServiceId?: string) =>
  invoke<PortValidation>("validate_service_port", { port, excludeServiceId });
export const getServiceLogs = (id: string) =>
  invoke<string[]>("get_service_logs", { id });
export const clearServiceLogs = (id: string) =>
  invoke("clear_service_logs", { id });
export const getDatastoreStartupErrors = () =>
  invoke<Record<string, unknown>>("get_datastore_startup_errors");
export const clearDatastoreStartupError = (id: string) =>
  invoke("clear_datastore_startup_error", { id });
export const getServiceCredentials = (id: string) =>
  invoke<ServiceCredentials>("get_service_credentials", { id });

// Cloudflared Tunnel
export const startQuickTunnel = (projectId: string) =>
  invoke<string>("start_quick_tunnel", { projectId });
export const stopQuickTunnel = (projectId: string) =>
  invoke("stop_quick_tunnel", { projectId });
export const getTunnelStatus = (projectId: string) =>
  invoke<TunnelStatusResponse>("get_tunnel_status", { projectId });
export const getAllTunnelStatuses = () =>
  invoke<Record<string, TunnelState>>("get_all_tunnel_statuses");
export const setSharingPassword = (projectId: string, enabled: boolean) =>
  invoke("set_sharing_password", { projectId, enabled });
