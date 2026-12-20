import type { Status } from "@/bindings";
import type { ManualProcess, ProcessView, Project } from "@/types";
import { hasProjectProcesses } from "./project-server";

export type ProjectSpace = "development" | "production";
export function projectSearch(search: Record<string, unknown>): {
  space?: ProjectSpace;
  site?: string;
} {
  const { space, site } = search;
  return {
    space: space === "development" || space === "production" ? space : undefined,
    // A malformed explicit target must land on the unavailable state.
    site: site === undefined || typeof site === "string" ? site : "",
  };
}

export function projectProcesses(
  project: Project,
  views: ProcessView[],
  manual: ManualProcess[],
  detected?: readonly string[],
) {
  const compiled = hasProjectProcesses(project);
  const primary =
    project.manual_port !== null
      ? manual.find((entry) => entry.port === project.manual_port)?.name
      : compiled
        ? "dev:server"
        : undefined;
  const byName = new Map(views.map((view) => [view.name, view]));
  const names = new Set([
    ...(primary ? [primary] : []),
    ...(compiled ? ["dev:server"] : []),
    ...(detected ?? []),
    ...views
      .filter(
        (row) =>
          detected === undefined ||
          !row.name.startsWith("dev:") ||
          !canStartProcess(row.status.state),
      )
      .map((row) => row.name),
    ...manual.map((entry) => entry.name),
  ]);
  const rows = Array.from(
    names,
    (name): ProcessView => byName.get(name) ?? { name, status: { state: "stopped" }, output: [] },
  );
  const server = primary ? byName.get(primary) : undefined;
  const live = rows.some(
    ({ status }) =>
      status.state === "running" || status.state === "starting" || status.state === "paused",
  );
  const details = buildDetails(compiled ? byName.get("dev:server") : undefined);
  return { rows, server, details, live };
}

export type ProcessState = Status["state"] | "preparing" | "compiling";
export function canStartProcess(state: ProcessState) {
  return state === "exited" || state === "stopped";
}

export function serverIndicator(
  status: Status["state"],
  details: ReturnType<typeof buildDetails>,
  preparing = false,
): ProcessState {
  if (preparing) return "preparing";
  if (status === "stopped") return status;
  if (details.problem && (status !== "running" || details.watching)) return "exited";
  if (status === "starting" && details.activity !== undefined) return "compiling";
  return status;
}

// The supervisor observes the entire attempt. The last forty log lines are
// for display only and may already belong to a different phase.
const ansiColor = new RegExp(String.fromCharCode(27) + "\\[[0-9;]*m", "g");
export function buildDetails(view?: ProcessView) {
  const build = view?.build;
  return {
    startedAt: build?.startedAt,
    activity: build?.activity ?? undefined,
    progress: build?.progress ?? undefined,
    duration: build?.duration ?? undefined,
    problem: build?.problem ?? undefined,
    errors: build?.errors ?? 0,
    watching: build?.watching ?? false,
    output: view?.output.map((line) => line.replace(ansiColor, "")) ?? [],
  };
}
