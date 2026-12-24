export type * from "@/bindings";

// Serde reads an absent `Option` field and always writes one, so specta exports
// one type per direction, and the plain name is their union. These names carry
// the direction the frontend sees: what the backend sends is `_Serialize`, and
// what a command takes is `_Deserialize`. Import them from here.
export type {
  CaddyStatusResponse_Serialize as CaddyStatusResponse,
  CompanionToolInfo_Serialize as CompanionToolInfo,
  CompilerInfo_Serialize as CompilerInfo,
  DeploymentSite_Serialize as DeploymentSite,
  DownloadProgress_Serialize as DownloadProgress,
  Integration_Serialize as Integration,
  ManualProcess_Serialize as ManualProcess,
  ModeStatus_Serialize as ModeStatus,
  NativePlanWarning_Serialize as NativePlanWarning,
  NativeSwitchPlan_Serialize as NativeSwitchPlan,
  PhpVersion_Serialize as PhpVersion,
  PkiStatus_Serialize as PkiStatus,
  PodmanStatus_Serialize as PodmanStatus,
  ProcessView_Serialize as ProcessView,
  Project_Serialize as Project,
  ProjectActivity_Serialize as ProjectActivity,
  ProjectBuild_Serialize as ProjectBuild,
  Server_Serialize as Server,
  ServerTunnel_Serialize as ServerTunnel,
  ServiceStatusResponse_Serialize as ServiceStatusResponse,
  ServiceVersionInfo_Serialize as ServiceVersionInfo,
  Settings_Serialize as Settings,
  ShellWarning_Serialize as ShellWarning,
  SiteDeployment_Serialize as SiteDeployment,
  Support_Serialize as Support,
  Team_Serialize as Team,
  TeamMember_Serialize as TeamMember,
  UnitStatus_Serialize as UnitStatus,
  UserBlob_Serialize as UserBlob,
  VpEnvListRemote_Serialize as VpEnvListRemote,
  VpRemoteVersion_Serialize as VpRemoteVersion,
} from "@/bindings";
export type {
  AddCustomServerParams_Deserialize as AddCustomServerParams,
  AddProviderServerParams_Deserialize as AddProviderServerParams,
  CreateLaravelProjectRequest_Deserialize as CreateLaravelProjectRequest,
  CreateSymfonyProjectRequest_Deserialize as CreateSymfonyProjectRequest,
  SettingsUpdate_Deserialize as SettingsUpdate,
  SiteRequest_Deserialize as SiteRequest,
} from "@/bindings";

import type {
  AppError,
  ServiceStatusResponse_Serialize as ServiceStatusResponse,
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

/**
 * Result envelope returned by every tauri-specta command.
 *
 * tauri-specta exports no named `Result` type, it inlines this union inside its
 * generated `typedError` helper. We re-export it under the historical name so
 * the frontend signatures that consume commands stay readable.
 */
export type Result<T, E> = { status: "ok"; data: T } | { status: "error"; error: E };

// Convenience type aliases for singleton status responses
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

/** Backend error kinds that signal a requested entity does not exist. */
const NOT_FOUND_ERROR_KINDS = new Set(["projectNotFound", "teamNotFound", "serviceNotFound"]);

/**
 * Whether an error represents a missing entity. Route loaders translate these
 * into a router `notFound()` so the route's not-found UI renders instead of the
 * generic error boundary.
 */
export function isNotFoundError(err: unknown): boolean {
  return isAppError(err) && NOT_FOUND_ERROR_KINDS.has(err.kind);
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
  CONTAINER: "container",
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
