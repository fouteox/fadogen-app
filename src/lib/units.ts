import type { TFunction } from "i18next";
import type { UnitRole, UnitStatus } from "@/types";

/**
 * What a Unit does for the project that deposited it, as the developer reads
 * it on that project's page (ADR 0013). The role travels with the
 * observation, so the page names each row without re-deriving a Quadlet
 * naming rule of its own.
 */
export function unitRoleLabel(t: TFunction, role: UnitRole): string {
  switch (role) {
    case "pod":
      return t("Pod");
    case "php":
      return t("PHP");
    case "rust":
      return "Laravel Rust";
    case "go":
      return "Laravel Go";
    case "database":
      return t("Database");
    case "cache":
      return t("Cache");
    case "typesense":
      return t("Typesense");
    case "garage":
      return t("Garage");
  }
}

export function isApplicationUnit({ role }: { role: UnitRole }) {
  return role === "php" || role === "rust" || role === "go";
}

/**
 * How an observed Unit reads: running, failed, or off on purpose. The
 * desired state is the one thing that tells a failure from a deliberate
 * off, and a deliberate off must never be painted as a failure (review of
 * PR #63).
 */
export type UnitTone = "active" | "failed" | "inactive";

export function unitTone(unit: UnitStatus): UnitTone {
  if (unit.active) return "active";
  return unit.desiredActive ? "failed" : "inactive";
}

/**
 * How a pod member reads, which its pod decides. A member cannot run
 * without its pod: while the pod is down, switched off or enabled and not
 * started yet, the member being down is explained by the pod's own row, and
 * reddening the three members beside it would only repeat that louder. A
 * member down under a RUNNING pod is the failure worth naming.
 */
export function memberTone(member: UnitStatus, pod: UnitStatus | null): UnitTone {
  if (pod?.active !== true) return member.active ? "active" : "inactive";
  return unitTone(member);
}

/** One member row of a project's panel: the Unit and the part it plays. */
export interface ProjectUnitRow {
  unit: UnitStatus;
  role: UnitRole;
}

/** What a project's panel shows of the one global observation. */
export interface ProjectUnitPanel {
  /** The project's pod, `null` while nothing of it is observed. */
  pod: UnitStatus | null;
  /** The members the pod's service drives, in the observation's order. */
  members: ProjectUnitRow[];
  /**
   * The Unit whose journal is open, `null` once it is no longer observed: a
   * Machine that stops takes the rows away, and a panel left behind would
   * turn into a read error instead of closing.
   */
  openUnit: UnitStatus | null;
}

/**
 * The Units of one project, picked out of the one global observation by the
 * identity its deposited copy is pinned to (ADR 0017), the pod told from
 * its members by the role each Unit carries.
 *
 * `identity` is null when THIS project never deposited a pod, having no
 * copy or one pinned to a deleted project's identity after a reused
 * hostname: that ghost's still-running services and journals belong to the
 * ghost, never
 * presented as this project's (review of PR #63). `observed` is null while
 * the Machine observes nothing, and an unobserved Unit has no state and no
 * journal to offer.
 */
export function projectUnitPanel(
  observed: UnitStatus[] | null,
  identity: string | null,
  openService: string | null,
): ProjectUnitPanel {
  const units =
    identity === null ? [] : (observed ?? []).filter((unit) => unit.project?.identity === identity);

  return {
    pod: units.find((unit) => unit.project?.role === "pod") ?? null,
    members: units.flatMap((unit) => {
      const role = unit.project?.role;
      return role === undefined || role === "pod" ? [] : [{ unit, role }];
    }),
    openUnit: units.find((unit) => unit.name === openService) ?? null,
  };
}

/**
 * Fadogen's own Units: the ones belonging to no project. That is all the
 * dashboard section shows, which after ADR 0025 is the `fadogen` network
 * alone, a project's pod and members going to its own page (issue #139).
 */
export function catalogUnits(observed: UnitStatus[] | null): UnitStatus[] {
  return (observed ?? []).filter((unit) => unit.project === null);
}

/**
 * Which journal a click leaves open: the one clicked, or none when it was
 * already the open one. One panel at a time.
 */
export function toggleOpenService(open: string | null, service: string): string | null {
  return open === service ? null : service;
}
