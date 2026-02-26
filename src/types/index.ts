export type * from "@/bindings";

import type {
  AppError,
  ServiceStatusResponse,
  StandardSingletonConfig,
  GarageConfig,
  ServiceStatus,
  DevMode,
  ServiceCategory,
  TeamRole,
  ServerStatus,
  CaddyStatus,
  Theme,
} from "@/bindings";

// Type aliases for backward compatibility with singleton status responses
export type ReverbStatusResponse = ServiceStatusResponse<StandardSingletonConfig>;
export type ReverbConfig = StandardSingletonConfig;
export type TypesenseStatusResponse = ServiceStatusResponse<StandardSingletonConfig>;
export type TypesenseConfig = StandardSingletonConfig;
export type GarageStatusResponse = ServiceStatusResponse<GarageConfig>;

// Re-export Language from i18n
import type { Language } from "@/i18n";
export type { Language };

/** Common shape for versioned items in runtime hooks. */
export interface VersionedItem {
  is_installed: boolean;
  update_available: boolean;
  is_default: boolean;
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
    typeof (err as { kind: unknown }).kind === "string" &&
    typeof (err as { message: unknown }).message === "string"
  );
}

export const THEME = {
  LIGHT: "light",
  DARK: "dark",
  SYSTEM: "system",
} as const satisfies Record<string, Theme>;

export const CADDY_STATUS = {
  STOPPED: "stopped",
  RUNNING: "running",
} as const satisfies Record<string, CaddyStatus>;

export const DEV_MODE = {
  NATIVE: "native",
  DOCKER: "docker",
} as const satisfies Record<string, DevMode>;

export const TEAM_ROLE = {
  ADMIN: "admin",
  MEMBER: "member",
} as const satisfies Record<string, TeamRole>;

export const SERVICE_CATEGORY = {
  DATABASE: "database",
  CACHE: "cache",
} as const satisfies Record<string, ServiceCategory>;

export const SERVICE_STATUS = {
  STOPPED: "stopped",
  RUNNING: "running",
  ERROR: "error",
  REQUESTED: "requested",
  DOWNLOADING: "downloading",
  EXTRACTING: "extracting",
  INITIALIZING: "initializing",
} as const satisfies Record<string, ServiceStatus>;

export const SERVER_STATUS = {
  CREATED: "created",
  WAITING_FOR_IP: "waiting_for_ip",
  PROVISIONING: "provisioning",
  READY: "ready",
  FAILED: "failed",
} as const satisfies Record<string, ServerStatus>;
