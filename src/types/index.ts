// TypeScript mirrors of Rust structs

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
  startupError: unknown;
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
  pkiCompleted: boolean;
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
export interface GeneratedIdentity {
  publicKey: string;
  mnemonic: string;
}

// Blob
export interface UserBlob {
  currentTeamId?: string;
  createdAt: number;
  updatedAt: number;
}

// TeamRole
export const TEAM_ROLE = {
  ADMIN: "admin",
  MEMBER: "member",
} as const;
export type TeamRole = (typeof TEAM_ROLE)[keyof typeof TEAM_ROLE];

export interface TeamMember {
  publicKey: string;
  name: string;
  role: TeamRole;
  addedAt: string;
}

// Integration types (must match Rust enums in domain/integrations/)
export type IntegrationType =
  | "cloudflare"
  | "digital_ocean"
  | "hetzner"
  | "hetzner_dns"
  | "vultr"
  | "linode"
  | "bunny"
  | "scaleway";

export type IntegrationCapability = "dns" | "vps_provider" | "tunnel" | "backup";

export type IntegrationCredentials =
  | { type: "bearer_token"; token: string }
  | { type: "api_key"; api_key: string }
  | {
      type: "cloudflare_auth";
      email: string;
      global_api_key: string;
      r2_access_key_id?: string;
      r2_secret_access_key?: string;
    }
  | { type: "access_key_and_secret"; access_key: string; secret_key: string; region: string };

export interface Integration {
  id: string;
  provider: string;
  credentials: string;
  createdAt: string;
}

export type ServerStrategy = "none" | "delete" | "detach";

// ServerStatus
export const SERVER_STATUS = {
  CREATED: "created",
  WAITING_FOR_IP: "waiting_for_ip",
  PROVISIONING: "provisioning",
  READY: "ready",
  FAILED: "failed",
} as const;
export type ServerStatus = (typeof SERVER_STATUS)[keyof typeof SERVER_STATUS];

export const CUSTOM_PROVIDER = "custom";

export interface Server {
  id: string;
  name: string;
  provider: string;
  ip: string;
  status: ServerStatus;
  providerServerId: string | null;
  integrationId: string | null;
  username: string | null;
  port: number | null;
  architecture: string | null;
  createdAt: string;
}

export interface ServerRegion {
  slug: string;
  displayName: string;
}

export interface ServerSpecs {
  vcpus: number;
  memoryMb: number;
  diskGb: number;
}

export interface ServerSize {
  slug: string;
  displayName: string;
  specs: ServerSpecs;
  priceMonthly: number;
  availableRegions: string[];
}

export interface Team {
  id: string;
  name: string;
  description: string | null;
  topicId: string | null;
  integrations: Integration[];
  servers: Server[];
  members: TeamMember[];
  memberCount: number;
  role: TeamRole;
  createdAt: string;
  updatedAt: string;
}

export interface CreatedInvitation {
  code: string;
  inviteId: string;
  timeoutSecs: number;
}

export interface JoinTeamResult {
  verificationCode: string;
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
  startupError: unknown;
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
  startupError: unknown;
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
  startupError: unknown;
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
  startupError: unknown;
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
