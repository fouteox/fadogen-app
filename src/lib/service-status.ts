import i18n, { type TFunction } from "i18next";
import type { InstallPhase } from "@/bindings";
import type { Support } from "@/types";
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

/** Whether a version can go: the app keeps one installed, which its projects run on. */
export function canRemoveVersion(
  versions: { version: string; is_installed: boolean }[],
  version: string,
): boolean {
  const installed = versions.filter((candidate) => candidate.is_installed);
  return installed.length > 1 && installed.some((candidate) => candidate.version === version);
}

/**
 * What a version row says of its update, which the row puts in parentheses:
 * the version change, or a package update when the catalogue republished the
 * installed version.
 */
export function getVersionUpdateInfo(
  t: TFunction,
  installed: string | null,
  published: string | null,
): string {
  return published === installed ? t("Package update available") : `${installed} → ${published}`;
}

/**
 * The badge a listed service wears while Homebrew retires its major, `null`
 * while it is supported.
 */
export function getSupportBadge(t: TFunction, support: Support): string | null {
  switch (support.state) {
    case "supported":
      return null;
    case "deprecated":
      return t("Deprecated");
    case "ended":
      return t("End of life");
  }
}

/**
 * What an installed service's page says while Homebrew retires its major,
 * `null` while it is supported. A deprecated version still receives updates
 * until Homebrew stops building it, then keeps working without any.
 */
export function getSupportNotice(t: TFunction, support: Support, locale?: string): string | null {
  switch (support.state) {
    case "supported":
      return null;
    case "deprecated":
      return support.updatesEndOn === null
        ? t("This version is deprecated and will stop receiving updates.")
        : t("This version is deprecated: it stops receiving updates on {{date}}.", {
            date: formatCalendarDay(support.updatesEndOn, locale),
          });
    case "ended":
      return t("This version has received no updates since {{date}}.", {
        date: formatCalendarDay(support.since, locale),
      });
  }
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
