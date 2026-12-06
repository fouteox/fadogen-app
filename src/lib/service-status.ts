import i18n, { type TFunction } from "i18next";
import type { InstallPhase } from "@/bindings";
import { SERVICE_STATUS, type ServiceStatus } from "@/types";
import { cn, formatCalendarDay } from "@/lib/utils";

const TRANSIENT_STATUSES = new Set<ServiceStatus>([
  SERVICE_STATUS.REQUESTED,
  SERVICE_STATUS.DOWNLOADING,
  SERVICE_STATUS.EXTRACTING,
  SERVICE_STATUS.INITIALIZING,
]);

export function isTransientStatus(status: ServiceStatus): boolean {
  return TRANSIENT_STATUSES.has(status);
}

interface ServiceActivity {
  /** Absent while the service is not listed yet. */
  status: ServiceStatus | undefined;
  /** One of the service's own gestures is in flight. */
  operating: boolean;
  /** A project is being generated. */
  projectGenerating: boolean;
}

/**
 * Whether the gestures of a database or a cache are grayed out: while the
 * service installs, while one of its own operations runs, and while a
 * project is being generated, the generator relying on the native instance
 * it resolved. ADR 0025 keeps the mode of the projects out of it.
 */
export function isServiceBusy({ status, operating, projectGenerating }: ServiceActivity): boolean {
  return projectGenerating || operating || (status !== undefined && isTransientStatus(status));
}

/**
 * What an installed service says of the update its catalogue publishes: a
 * repackaged archive at the installed version is a package update, a newer
 * release shows the version change.
 */
export function getUpdateLabel(
  t: TFunction,
  installed: string | undefined,
  published: string | null,
): string {
  return published === installed ? t("Package update available") : `(${installed} → ${published})`;
}

/**
 * What an installed service says once upstream support of its major ended,
 * `null` while it is supported. The version keeps working but receives no
 * update anymore.
 */
export function getSupportEndedNotice(
  t: TFunction,
  supportEndedOn: string | null,
  locale?: string,
): string | null {
  if (supportEndedOn === null) return null;
  return t("Upstream support ended on {{date}}. This version no longer receives updates.", {
    date: formatCalendarDay(supportEndedOn, locale),
  });
}

export function getInstallPhaseLabel(phase: InstallPhase): string {
  switch (phase) {
    case "requested":
      return i18n.t("Requesting...");
    case "downloading":
      return i18n.t("Downloading...");
    case "extracting":
      return i18n.t("Extracting...");
    case "initializing":
      return i18n.t("Initializing...");
  }
}

export function getServiceStatusBadgeClasses(status: ServiceStatus, isInstalling = false): string {
  return cn(
    status === SERVICE_STATUS.RUNNING && "bg-success/15 text-success",
    status === SERVICE_STATUS.ERROR && "bg-destructive/15 text-destructive",
    isInstalling && "bg-info/15 text-info",
  );
}

export function getServiceStatusBadgeVariant(status: ServiceStatus): "default" | "secondary" {
  return status === SERVICE_STATUS.RUNNING ? "default" : "secondary";
}

export function getServiceStatusLabel(status: ServiceStatus): string {
  switch (status) {
    case SERVICE_STATUS.RUNNING:
      return i18n.t("Running");
    case SERVICE_STATUS.ERROR:
      return i18n.t("Error");
    case SERVICE_STATUS.REQUESTED:
      return i18n.t("Installing");
    case SERVICE_STATUS.DOWNLOADING:
      return i18n.t("Downloading");
    case SERVICE_STATUS.EXTRACTING:
      return i18n.t("Extracting");
    case SERVICE_STATUS.INITIALIZING:
      return i18n.t("Initializing");
    default:
      return i18n.t("Stopped");
  }
}
