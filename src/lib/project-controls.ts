import type { NativeOctaneState } from "@/bindings";
import type { PhpVersion, Project, UnitStatus } from "@/types";
import { phpRowState, podRowState, type ProjectLinks } from "./project-list";
import { isApplicationUnit, projectUnitPanel, unitTone, memberTone } from "./units";
import { isServedByPhp } from "./project-server";
import { canStartProcess, serverIndicator, type projectProcesses } from "./project-workspace";

interface NativeInput {
  project: Project;
  processes: ReturnType<typeof projectProcesses>;
  versions?: PhpVersion[];
  octane?: NativeOctaneState;
  available: boolean;
  preparing?: boolean;
}

export function nativeControls({
  project,
  processes,
  versions,
  octane,
  available,
  preparing,
}: NativeInput) {
  const { server, details, rows } = processes;
  const php = isServedByPhp(project);
  const fpm = phpRowState(project, versions);
  const phpState = project.octane
    ? !octane || octane.state === "off"
      ? "unknown"
      : octane.state
    : fpm === "served"
      ? "running"
      : fpm === "failed"
        ? "exited"
        : fpm;
  const actual = server?.status.state ?? "stopped";
  const state = php
    ? phpState
    : !available
      ? "unknown"
      : project.manual_port === null
        ? serverIndicator(actual, details, preparing)
        : actual;
  // A watcher awaiting a file change still owns its server even after a compiler error.
  const startAction = php
    ? project.octane && (state === "stopped" || state === "exited")
      ? "octane"
      : undefined
    : available && canStartProcess(actual) && !preparing
      ? "processes"
      : undefined;
  return {
    state,
    phpState,
    startAction,
    showStartAll:
      available &&
      !preparing &&
      !startAction &&
      rows.some((row) => canStartProcess(row.status.state)),
  } as const;
}

export function podJournal(
  observed: UnitStatus[] | null,
  identity?: string,
  selected?: string,
  applicationReady?: boolean | null,
) {
  const { pod, members } = projectUnitPanel(observed, identity ?? null, null);
  const units = (pod ? [{ unit: pod, role: "pod" as const }, ...members] : members).map(
    ({ unit, role }) => {
      const tone = role === "pod" ? unitTone(unit) : memberTone(unit, pod);
      return {
        role,
        name: unit.name,
        state: tone === "active" ? "running" : tone === "failed" ? "exited" : "stopped",
      } as const;
    },
  );
  const active =
    units.find((item) => item.name === selected) ?? units.find(isApplicationUnit) ?? units[0];
  return { units, active, state: podRowState(observed, identity, applicationReady) };
}

export function projectIndicator(state: ProjectLinks["state"]) {
  return (
    { linked: "linked", none: "unlinked", removing: "removing", unknown: "unknown" } as const
  )[state];
}
