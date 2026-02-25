import i18n from "i18next";
import type { InstallPhase } from "@/bindings";
import { SERVICE_STATUS, type ServiceStatus } from "@/types";

const TRANSIENT_STATUSES = new Set<ServiceStatus>([
  SERVICE_STATUS.REQUESTED,
  SERVICE_STATUS.DOWNLOADING,
  SERVICE_STATUS.EXTRACTING,
  SERVICE_STATUS.INITIALIZING,
]);

export function isTransientStatus(status: ServiceStatus): boolean {
  return TRANSIENT_STATUSES.has(status);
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
