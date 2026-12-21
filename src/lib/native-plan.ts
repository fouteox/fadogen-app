import type { ServiceType, SharedService } from "@/bindings";
import type { NativeSwitchPlan } from "@/types";

/** The plan of a project that needs nothing to come back native. */
export const EMPTY_NATIVE_PLAN: NativeSwitchPlan = {
  phpInstall: null,
  installs: [],
  envWrites: [],
  warnings: [],
  blocked: null,
};

/**
 * Whether a switch back to the Native mode has nothing to show: the machine
 * already runs what the project needs, where its `.env` says, and loses
 * nothing on this platform. The switch then goes straight through; anything
 * else opens the plan the developer validates (ADR 0025).
 *
 * Warnings count: they install nothing and write nothing, but they are what
 * the developer decides with. A block counts too: it is why the switch
 * cannot happen.
 */
export function isNativePlanEmpty(plan: NativeSwitchPlan): boolean {
  return (
    plan.phpInstall === null &&
    plan.installs.length === 0 &&
    plan.envWrites.length === 0 &&
    plan.warnings.length === 0 &&
    plan.blocked === null
  );
}

/** Whether the plan installs or writes anything once the developer confirms. */
export function nativePlanActs(plan: NativeSwitchPlan): boolean {
  return plan.phpInstall !== null || plan.installs.length > 0 || plan.envWrites.length > 0;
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
