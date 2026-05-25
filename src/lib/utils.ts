import i18n from "i18next";
import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";
import { isAppError } from "@/types";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

/**
 * Maps error `kind` to a static i18n key so the extractor can detect them.
 * Returns null for unknown kinds (fallback to raw message).
 */
function translateAppError(kind: string, args: Record<string, unknown>): string | null {
  const opts = args as Record<string, string>;
  switch (kind) {
    // InfraError
    case "database":
      return i18n.t("Database error: {{detail}}", opts);
    case "migration":
      return i18n.t("Database migration failed: {{detail}}", opts);
    case "io":
      return i18n.t("I/O error: {{detail}}", opts);
    case "path":
      return i18n.t("Path error: {{detail}}", opts);
    case "download":
      return i18n.t("Download error: {{detail}}", opts);
    case "keyring":
      return i18n.t("Keyring error: {{detail}}", opts);
    case "ssh":
      return i18n.t("SSH error: {{detail}}", opts);
    // ServiceError
    case "portInUse":
      return i18n.t("Port {{port}} is already in use by {{processInfo}}", opts);
    case "serviceNotFound":
      return i18n.t("Service not found: {{id}}", opts);
    case "serviceAlreadyRunning":
      return i18n.t("Service {{id}} is already running", opts);
    case "serviceNotRunning":
      return i18n.t("Service {{id}} is not running", opts);
    case "serviceInitFailed":
      return i18n.t("Service initialization failed: {{detail}}", opts);
    case "dockerNotInstalled":
      return i18n.t("Docker is not installed", opts);
    case "dockerNotRunning":
      return i18n.t("Docker daemon is not running", opts);
    case "dockerComposeNotAvailable":
      return i18n.t("Docker Compose is not available", opts);
    case "traefikStartFailed":
      return i18n.t("Traefik failed to start: {{detail}}", opts);
    case "traefikStopFailed":
      return i18n.t("Traefik failed to stop: {{detail}}", opts);
    case "tunnelAlreadyActive":
      return i18n.t("Tunnel already active for project {{id}}", opts);
    case "tunnelTimeout":
      return i18n.t("Tunnel startup timed out", opts);
    case "tunnelStartFailed":
      return i18n.t("Tunnel startup failed: {{detail}}", opts);
    case "cloudflaredNotFound":
      return i18n.t("cloudflared binary not found", opts);
    case "configGeneration":
      return i18n.t("Config generation failed: {{detail}}", opts);
    case "pki":
      return i18n.t("PKI error: {{detail}}", opts);
    case "invalidInput":
      return i18n.t("Invalid input: {{detail}}", opts);
    case "versionNotFound":
      return i18n.t("{{service}} version {{version}} not found", opts);
    case "alreadyInstalled":
      return i18n.t("{{name}} is already installed", opts);
    case "metadataUnavailable":
      return i18n.t("{{detail}} metadata unavailable", opts);
    case "shell":
      return i18n.t("Shell error: {{detail}}", opts);
    // ProjectError
    case "projectNotFound":
      return i18n.t("Project not found: {{id}}", opts);
    case "projectAlreadyExists":
      return i18n.t("Project already exists at path: {{path}}", opts);
    case "hostnameCollision":
      return i18n.t("Hostname collision: too many projects named {{name}}", opts);
    case "watcherError":
      return i18n.t("Directory watcher error: {{detail}}", opts);
    case "generationFailed":
      return i18n.t("Project generation failed at step '{{step}}': {{detail}}", opts);
    case "commandFailed":
      return i18n.t("Command '{{command}}' failed: {{detail}}", opts);
    // TeamError
    case "teamNotFound":
      return i18n.t("Team not found: {{id}}", opts);
    case "memberAlreadyExists":
      return i18n.t("Member already exists: {{publicKey}}", opts);
    case "memberNotFound":
      return i18n.t("Member not found: {{publicKey}}", opts);
    case "notAdmin":
      return i18n.t("Admin rights required for: {{action}}", opts);
    case "cannotRemoveSelf":
      return i18n.t("Cannot remove yourself: {{detail}}", opts);
    case "lastAdmin":
      return i18n.t("Cannot remove or demote the last admin: {{detail}}", opts);
    case "noTeamSelected":
      return i18n.t("No team selected", opts);
    case "invitationError":
      return i18n.t("Invitation error: {{detail}}", opts);
    case "sync":
      return i18n.t("Sync error: {{detail}}", opts);
    case "crypto":
      return i18n.t("Crypto error: {{detail}}", opts);
    case "signatureInvalid":
      return i18n.t("Signature invalid: {{detail}}", opts);
    case "identity":
      return i18n.t("Identity error: {{detail}}", opts);
    // IdentityError
    case "blob":
      return i18n.t("Blob error: {{detail}}", opts);
    // IntegrationError
    case "integrationValidation":
      return i18n.t("Integration validation failed: {{detail}}", opts);
    case "cloudProviderError":
      return i18n.t("Cloud provider error: {{detail}}", opts);
    default:
      return null;
  }
}

/**
 * Extracts a translated message from an unknown error.
 * Automatically translates AppError using the kind-based mapping for proper i18n extraction.
 */
export function getErrorMessage(error: unknown, fallback: string): string {
  if (isAppError(error)) {
    return translateAppError(error.kind, error.args ?? {}) ?? error.message;
  }
  if (error instanceof Error) {
    return error.message;
  }
  if (typeof error === "object" && error !== null && "message" in error) {
    return String((error as { message: unknown }).message);
  }
  if (typeof error === "string") {
    return error;
  }
  return fallback;
}
