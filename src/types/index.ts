// Miroir des structs Rust

import type { Language } from "@/i18n";
export type { Language };

// Structured error from backend with i18n message template
export type AppError = {
  kind: string;
  message: string;
  args: Record<string, unknown>;
};

/**
 * Type guard to check if an error is a structured AppError from the backend.
 */
export function isAppError(err: unknown): err is AppError {
  return (
    typeof err === "object" &&
    err !== null &&
    "kind" in err &&
    "message" in err &&
    typeof (err as { kind: unknown }).kind === "string" &&
    typeof (err as { message: unknown }).message === "string"
  );
}

export interface Project {
  id: string;
  path: string;
  name: string;
  local_url: string;
  php_version: string;
  node_version: string;
  watched_directory_id: string | null;
  sharing_password: string | null;
  sharing_password_hash: string | null;
  created_at: string;
  updated_at: string;
}

export interface PhpVersion {
  version: string;
  short: string;
  is_default: boolean;
  is_installed: boolean;
  fpm_status: "stopped" | "running" | "not_installed";
  installed_patch: string | null;
  latest_patch: string | null;
  update_available: boolean;
}

export interface NodeVersion {
  major: string;
  is_default: boolean;
  is_installed: boolean;
  installed_patch: string | null;
  latest_patch: string | null;
  update_available: boolean;
  is_lts: boolean;
  is_eol: boolean;
}

export interface DownloadProgress {
  version: string;
  bytes_downloaded: number;
  total_bytes: number;
  percentage: number;
}

export interface PhpConfig {
  upload_max_filesize: number;
  memory_limit: number;
}

export interface ComposerInfo {
  version: string;
  is_installed: boolean;
  latest_version: string | null;
  update_available: boolean;
}

export interface ComposerDownloadProgress {
  bytes_downloaded: number;
  total_bytes: number;
  percentage: number;
}

export interface BunInfo {
  version: string;
  is_installed: boolean;
  latest_version: string | null;
  update_available: boolean;
}

export interface BunDownloadProgress {
  bytes_downloaded: number;
  total_bytes: number;
  percentage: number;
}

export interface WatchedDirectory {
  id: string;
  path: string;
  created_at: string;
}

// CaddyStatus
export const CADDY_STATUS = {
  STOPPED: "stopped",
  RUNNING: "running",
} as const;
export type CaddyStatus = (typeof CADDY_STATUS)[keyof typeof CADDY_STATUS];

// DevMode
export const DEV_MODE = {
  NATIVE: "native",
  DOCKER: "docker",
} as const;
export type DevMode = (typeof DEV_MODE)[keyof typeof DEV_MODE];

// ModeStatus
export interface ModeStatus {
  currentMode: DevMode;
  dockerAvailable: boolean;
  dockerRunning: boolean;
  composeAvailable: boolean;
  traefikRunning: boolean;
  caddyRunning: boolean;
}

// DockerAvailability
export interface DockerAvailability {
  installed: boolean;
  running: boolean;
  compose: boolean;
}

export interface CaddyStatusResponse {
  status: CaddyStatus;
  /** Serialized AppError for i18n translation, or null if no error. */
  startupError: AppError | null;
}

// Theme
export const THEME = {
  LIGHT: "light",
  DARK: "dark",
  SYSTEM: "system",
} as const;
export type Theme = (typeof THEME)[keyof typeof THEME];

export interface Settings {
  onboardingCompleted: boolean;
  phpDefaultVersion: string;
  theme: Theme;
  sidebarExpanded: boolean;
  userName: string | null;
  language: Language | null;
  preferredIde: string | null;
  minimizeOnStartup: boolean;
  autostart: boolean;
}

export interface SettingsUpdate {
  onboardingCompleted?: boolean;
  phpDefaultVersion?: string;
  theme?: Theme;
  sidebarExpanded?: boolean;
  userName?: string;
  language?: Language;
  preferredIde?: string;
  minimizeOnStartup?: boolean;
  autostart?: boolean;
}

export interface IdeInfo {
  id: string;
  displayName: string;
}

// Identity
export interface KeyPair {
  publicKey: string;
  privateKey: string;
}

// Blob
export interface UserBlob {
  version: number;
  teamRepos: string[];
  createdAt: number;
  updatedAt: number;
}

// SyncStatus
export const SYNC_STATUS = {
  LOCAL_ONLY: "local_only",
  SYNCED: "synced",
  OUT_OF_SYNC: "out_of_sync",
} as const;
export type SyncStatus = (typeof SYNC_STATUS)[keyof typeof SYNC_STATUS];

export interface BlobMetadata {
  syncStatus: SyncStatus;
  syncUrl: string | null;
  lastSyncAt: number | null;
  etag: string | null;
}

export interface BlobSyncUpdate {
  lastSyncAt?: number;
  etag?: string;
}

// TeamRole
export const TEAM_ROLE = {
  ADMIN: "admin",
  MEMBER: "member",
} as const;
export type TeamRole = (typeof TEAM_ROLE)[keyof typeof TEAM_ROLE];

// TeamSyncStatus
export const TEAM_SYNC_STATUS = {
  PENDING: "pending",
  SYNCED: "synced",
  ERROR: "error",
} as const;
export type TeamSyncStatus = (typeof TEAM_SYNC_STATUS)[keyof typeof TEAM_SYNC_STATUS];

export interface TeamMember {
  publicKey: string;
  name: string;
  role: TeamRole;
  addedAt: string;
}

export interface Integration {
  id: string;
  provider: string;
  name: string;
  token: string;
  createdAt: string;
}

export interface Server {
  id: string;
  name: string;
  provider: string;
  ip: string;
  integrationId: string;
  createdAt: string;
}

/**
 * Unified team model.
 * A team can be local (syncUrl is null) or synced via GitHub (syncUrl is set).
 */
export interface Team {
  id: string;
  name: string;
  description: string | null;
  // Sync fields (null = local team)
  syncUrl: string | null;
  syncStatus: TeamSyncStatus | null;
  lastSyncAt: number | null;
  // Data
  integrations: Integration[];
  servers: Server[];
  members: TeamMember[];
  memberCount: number;
  role: TeamRole;
  // Timestamps
  createdAt: string;
  updatedAt: string;
}

// Datastore Services
export type ServiceType = "mariadb" | "mysql" | "postgresql" | "redis" | "valkey";

export const SERVICE_CATEGORY = {
  DATABASE: "database",
  CACHE: "cache",
} as const;

export type ServiceCategory = (typeof SERVICE_CATEGORY)[keyof typeof SERVICE_CATEGORY];

// ServiceStatus
export const SERVICE_STATUS = {
  STOPPED: "stopped",
  RUNNING: "running",
  ERROR: "error",
  INSTALLING: "installing",
} as const;
export type ServiceStatus = (typeof SERVICE_STATUS)[keyof typeof SERVICE_STATUS];

export interface ServiceVersionInfo {
  id: string;
  serviceType: ServiceType;
  category: ServiceCategory;
  displayName: string;
  major: string;
  minor: string;
  port: number;
  autoStart: boolean;
  status: ServiceStatus;
  installedAt: string;
  latestMinor: string | null;
  updateAvailable: boolean;
}

export interface AvailableServiceVersion {
  serviceType: ServiceType;
  category: ServiceCategory;
  displayName: string;
  major: string;
  latest: string;
  isInstalled: boolean;
}

export interface ServiceDownloadProgress {
  serviceId: string;
  bytesDownloaded: number;
  totalBytes: number;
  percentage: number;
}

export type PortValidation =
  | { status: "available" }
  | { status: "in_use_by_system"; processName: string; pid: number }
  | { status: "in_use_by_service"; serviceId: string };

export interface ServiceCredentials {
  envVars: [string, string][];
  envString: string;
}

// Reverb
export const REVERB_STATUS = {
  NOT_INSTALLED: "not_installed",
  STOPPED: "stopped",
  RUNNING: "running",
} as const;
export type ReverbStatus = (typeof REVERB_STATUS)[keyof typeof REVERB_STATUS];

export interface ReverbConfig {
  version: string;
  port: number;
  autoStart: boolean;
  installedAt: string;
}

export interface ReverbStatusResponse {
  status: ReverbStatus;
  startupError: unknown | null;
  config: ReverbConfig | null;
  latestVersion: string | null;
  updateAvailable: boolean;
}

export interface ReverbDownloadProgress {
  bytesDownloaded: number;
  totalBytes: number;
  percentage: number;
}

// Garage
export const GARAGE_STATUS = {
  NOT_INSTALLED: "not_installed",
  STOPPED: "stopped",
  RUNNING: "running",
} as const;
export type GarageStatus = (typeof GARAGE_STATUS)[keyof typeof GARAGE_STATUS];

export interface GarageConfig {
  version: string;
  s3Port: number;
  autoStart: boolean;
  isInitialized: boolean;
  rpcSecret: string;
  installedAt: string;
}

export interface GarageStatusResponse {
  status: GarageStatus;
  startupError: unknown | null;
  config: GarageConfig | null;
  latestVersion: string | null;
  updateAvailable: boolean;
}

export interface GarageDownloadProgress {
  bytesDownloaded: number;
  totalBytes: number;
  percentage: number;
}

// Typesense
export const TYPESENSE_STATUS = {
  NOT_INSTALLED: "not_installed",
  STOPPED: "stopped",
  RUNNING: "running",
} as const;
export type TypesenseStatus = (typeof TYPESENSE_STATUS)[keyof typeof TYPESENSE_STATUS];

export interface TypesenseConfig {
  version: string;
  port: number;
  autoStart: boolean;
  installedAt: string;
}

export interface TypesenseStatusResponse {
  status: TypesenseStatus;
  startupError: unknown | null;
  config: TypesenseConfig | null;
  latestVersion: string | null;
  updateAvailable: boolean;
}

export interface TypesenseDownloadProgress {
  bytesDownloaded: number;
  totalBytes: number;
  percentage: number;
}

// Mailpit
export interface MailpitStatusResponse {
  status: "running" | "stopped";
  startupError: unknown | null;
  smtpPort: number;
  uiPort: number;
}

// Cloudflared Tunnel
export type TunnelState =
  | { status: "idle" }
  | { status: "starting" }
  | { status: "running"; url: string }
  | { status: "stopping" }
  | { status: "failed"; error: string };

export interface TunnelStatusResponse {
  state: TunnelState;
}
