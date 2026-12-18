import type { ManualProcess, ProcessView, Project, Status } from "@/bindings";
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

export function projectProcesses(project: Project, views: ProcessView[], manual: ManualProcess[]) {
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
    ...byName.keys(),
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
  const details = buildDetails(compiled ? (byName.get("dev:server")?.output ?? []) : []);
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

// Interpret only compiler diagnostics and explicit watcher boundaries.
// Never pass a path printed by project code to a native opener.
const ansiColor = new RegExp(String.fromCharCode(27) + "\\[[0-9;]*m", "g");
export function buildDetails(lines: string[]) {
  let watching = false;
  let activity: string | undefined;
  let progress: { done: number; total: number } | undefined;
  let errors = 0;
  let problem: { message: string; location?: string } | undefined;
  let duration: string | undefined;
  const output: string[] = [];
  for (const raw of lines) {
    const line = raw.replace(ansiColor, "");
    const count = /^\s*Building\s+\[[^\]]+\]\s+(\d+)\/(\d+)(?::\s*(.*))?/.exec(line);
    if (count) {
      const done = Number(count[1]),
        total = Number(count[2]);
      if (total > 0 && done < total) progress = { done, total };
      else progress = undefined;
      activity = count[3] ?? "";
      continue;
    }
    output.push(line);
    if (line.startsWith("[nodemon] app crashed")) watching = true;
    const compiling = /^\s*Compiling (.+)/.exec(line);
    const finished = /^\s*Finished .+ in (.+)/.exec(line);
    if (
      finished ||
      /^\s*Running `|^\[nodemon\] (?:restarting|starting)|^building\.\.\.|^running\.\.\./.test(line)
    ) {
      activity = line.startsWith("building...") ? "" : undefined;
      progress = undefined;
      problem = undefined;
      errors = 0;
      watching = false;
      if (finished) duration = finished[1];
      else if (!line.trimStart().startsWith("Running ")) duration = undefined;
    } else if (compiling) {
      activity = compiling[1];
    } else {
      const rust = /^error(?:\[\w+\])?: (.+)/.exec(line);
      const go = /^(.+\.go:\d+(?::\d+)?): (.+)/.exec(line);
      if (go || rust) {
        if (!problem || !rust?.[1].startsWith("could not compile ")) errors++;
        if (!problem) problem = go ? { message: go[2], location: go[1] } : { message: rust![1] };
        activity = undefined;
        progress = undefined;
      } else if (errors === 1 && problem && !problem.location) {
        const path = /^\s*--> (.+:\d+:\d+)/.exec(line);
        if (path) problem.location = path[1];
      }
    }
  }
  return { activity, progress, problem, errors, output, duration, watching };
}
