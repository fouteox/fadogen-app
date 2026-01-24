// Miroir des structs Rust

import type { Language } from "@/i18n";
export type { Language };

// Error types from backend - structured with i18n args
export type AppErrorArgs = {
  // Errors with structured arguments for i18n interpolation
  portInUse: { port: number; processInfo: string };
  phpNotFound: { version: string };
  fpmNotRunning: { version: string };
  projectNotFound: { id: string };
  projectAlreadyExists: { path: string };
  teamNotFound: { id: string };
  hostnameCollision: { name: string };
  memberAlreadyExists: { publicKey: string };
  memberNotFound: { publicKey: string };
  // Errors with detail message
  database: { detail: string };
  io: { detail: string };
  path: { detail: string };
  configGeneration: { detail: string };
  watcherError: { detail: string };
  download: { detail: string };
  keyring: { detail: string };
  identity: { detail: string };
  blob: { detail: string };
  crypto: { detail: string };
  accessDenied: { reason: string };
  teamAlreadyJoined: { id: string };
  notAdmin: { action: string };
  gitHubPushFailed: { detail: string };
  // Errors without arguments
  caddyAlreadyRunning: null;
  caddyNotRunning: null;
};

export type AppErrorKind = keyof AppErrorArgs;

export type AppError<K extends AppErrorKind = AppErrorKind> = {
  kind: K;
  args: AppErrorArgs[K];
};

/**
 * Type guard to check if an error is a structured AppError from the backend.
 */
export function isAppError(err: unknown): err is AppError {
  return (
    typeof err === "object" &&
    err !== null &&
    "kind" in err &&
    typeof (err as { kind: unknown }).kind === "string"
  );
}

export interface Project {
  id: string;
  path: string;
  name: string;
  local_url: string;
  php_version: string;
  watched_directory_id: string | null;
  created_at: string;
  updated_at: string;
}

export interface PhpVersion {
  version: string;
  short: string;
  is_default: boolean;
  is_installed: boolean;
  fpm_status: "stopped" | "running" | "not_installed";
}

export interface DownloadProgress {
  version: string;
  bytes_downloaded: number;
  total_bytes: number;
  percentage: number;
}

export interface WatchedDirectory {
  id: string;
  path: string;
  created_at: string;
}

export type CaddyStatus = "stopped" | "running";

export interface CaddyStatusResponse {
  status: CaddyStatus;
  /** Serialized AppError for i18n translation, or null if no error. */
  startupError: AppError | null;
}

// Settings
export type Theme = "light" | "dark" | "system";

export interface Settings {
  onboardingCompleted: boolean;
  phpDefaultVersion: string;
  theme: Theme;
  sidebarExpanded: boolean;
  userName: string | null;
  language: Language | null;
}

export interface SettingsUpdate {
  onboardingCompleted?: boolean;
  phpDefaultVersion?: string;
  theme?: Theme;
  sidebarExpanded?: boolean;
  userName?: string;
  language?: Language;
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

// Blob Sync
export type SyncStatus = "local_only" | "synced" | "out_of_sync";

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

// Teams
export type TeamRole = "admin" | "member";
export type TeamSyncStatus = "pending" | "synced" | "error";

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
