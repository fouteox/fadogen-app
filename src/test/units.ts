import type { ModeStatus, UnitRole, UnitStatus } from "@/types";

/** The identity every fixture project's deposited copy is pinned to. */
export const IDENTITY = "a1b2c3d4";

/** One observed Unit of a project, running and meant to be. */
export function projectUnit(
  name: string,
  role: UnitRole,
  identity = IDENTITY,
  overrides: Partial<UnitStatus> = {},
): UnitStatus {
  return { name, active: true, desiredActive: true, project: { identity, role }, ...overrides };
}

/** One Unit of the static catalog: it belongs to no project. */
export function catalogUnit(name: string, overrides: Partial<UnitStatus> = {}): UnitStatus {
  return { name, active: true, desiredActive: true, project: null, ...overrides };
}

/** A project's pod and its three members, in the order the backend observes them. */
export function fullProject(identity = IDENTITY): UnitStatus[] {
  return [
    projectUnit("fadogen-app-pod.service", "pod", identity),
    projectUnit("fadogen-app-php.service", "php", identity),
    projectUnit("fadogen-app-db.service", "database", identity),
    projectUnit("fadogen-app-cache.service", "cache", identity),
  ];
}

/**
 * A mode status whose observation is exactly `units`: `null` is the Machine
 * observing nothing, which is what a stopped one does.
 */
export function modeStatus(units: UnitStatus[] | null): ModeStatus {
  return {
    hasContainerProjects: true,
    podman: {
      installed: true,
      version: "6.0.2",
      minimumVersion: "5.4",
      platformSupported: true,
      probeError: null,
      wslCommand: null,
      unavailableReason: null,
    },
    hasMachine: true,
    machine: units === null ? "stopped" : "running",
    hostWarnings: [],
    units,
    caddyRunning: true,
    startupReconciliationError: null,
    imagePullProgress: null,
  };
}
