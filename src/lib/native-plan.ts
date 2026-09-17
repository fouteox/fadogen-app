import type { TFunction } from "i18next";
import type { DataCopyPhase, NativeSwitchPlan, ServiceType, SharedService } from "@/bindings";

/**
 * Whether a switch back to the Native mode has nothing to show: the machine
 * already runs what the project needs, where its `.env` says, and loses
 * nothing on this platform. The switch then goes straight through; anything
 * else opens the plan the developer validates (ADR 0025).
 *
 * Warnings count: they install nothing and write nothing, but they are what
 * the developer decides with.
 */
export function isNativePlanEmpty(plan: NativeSwitchPlan): boolean {
  return plan.installs.length === 0 && plan.envWrites.length === 0 && plan.warnings.length === 0;
}

/** How each engine spells its own name. Product names, never translated. */
const SERVICE_LABELS: Record<ServiceType, string> = {
  mariadb: "MariaDB",
  mysql: "MySQL",
  postgresql: "PostgreSQL",
  redis: "Redis",
  valkey: "Valkey",
};

const SHARED_SERVICE_LABELS: Record<SharedService, string> = {
  typesense: "Typesense",
  garage: "Garage",
};

export function serviceLabel(service: ServiceType): string {
  return SERVICE_LABELS[service];
}

export function sharedServiceLabel(service: SharedService): string {
  return SHARED_SERVICE_LABELS[service];
}

/**
 * What the project's data is doing at its switch, one sentence per phase
 * (ADR 0025). A logical dump does not announce its size, so this is what
 * replaces a percentage.
 */
export function dataCopyPhaseLabel(t: TFunction, phase: DataCopyPhase): string {
  switch (phase) {
    case "savingTarget":
      return t("Saving the database this project is moving to…");
    case "copying":
      return t("Copying the project's data…");
    case "restoringTarget":
      return t("The copy failed: putting the database back as it was…");
  }
}
