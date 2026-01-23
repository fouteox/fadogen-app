// Miroir des structs Rust

import type { Language } from "@/i18n";
export type { Language };

// Error types from backend
export type AppErrorKind =
  | "database"
  | "io"
  | "path"
  | "phpNotFound"
  | "fpmNotRunning"
  | "configGeneration"
  | "caddyAlreadyRunning"
  | "caddyNotRunning"
  | "projectNotFound"
  | "projectAlreadyExists"
  | "teamNotFound"
  | "hostnameCollision"
  | "watcherError"
  | "download"
  | "keyring"
  | "identity"
  | "blob"
  | "crypto"
  | "accessDenied"
  | "teamAlreadyJoined"
  | "memberAlreadyExists"
  | "memberNotFound"
  | "notAdmin"
  | "gitHubPushFailed";

export interface AppError {
  kind: AppErrorKind;
  message: string;
}

/**
 * Type guard to check if an error is a structured AppError from the backend.
 */
export function isAppError(err: unknown): err is AppError {
  return (
    typeof err === "object" &&
    err !== null &&
    "kind" in err &&
    "message" in err &&
    typeof (err as AppError).kind === "string" &&
    typeof (err as AppError).message === "string"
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
