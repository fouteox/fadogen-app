import type { ProcessView, Project } from "@/bindings";
import { isServedByPhp } from "./project-server";
import { type buildDetails, type ProcessState, serverIndicator } from "./project-workspace";

type JournalState = ProcessState | "unknown";

export interface JournalInput {
  project: Project;
  rows: ProcessView[];
  details: ReturnType<typeof buildDetails>;
  phpState: JournalState;
  preparing?: boolean;
}

export function processJournal(
  { project, rows, details, phpState, preparing }: JournalInput,
  chosen?: string,
) {
  const panes: { name: string; state: JournalState }[] = rows.map((row) => ({
    name: row.name,
    state:
      row.name === "dev:server"
        ? serverIndicator(row.status.state, details, preparing)
        : row.status.state,
  }));
  if (isServedByPhp(project)) panes.unshift({ name: "dev:php", state: phpState });
  const selected = panes.find((pane) => pane.name === chosen) ?? panes[0];
  const active = rows.find((row) => row.name === selected?.name);
  const server = active?.name === "dev:server";
  const output = server ? details.output : (active?.output ?? []);
  const state = selected?.state ?? "stopped";
  return {
    panes,
    selected,
    active,
    server,
    output,
    state,
    progress: server && state === "compiling" ? details.progress : undefined,
    problem: server && state === "exited" ? details.problem : undefined,
    working: isStarting(state),
    canControl: !!active && state !== "paused" && (!server || rows.length > 1),
  };
}

export function isStarting(state: JournalState) {
  return state === "starting" || state === "preparing" || state === "compiling";
}

export interface JournalMemory {
  starts: Map<string, number>;
  offsets: Map<string, number>;
  snapshots: Map<string, string[]>;
  attempt?: number;
}

// Keep an observed attempt across preparation, compilation and port binding.
// A new server attempt can start between two observations of the same phase.
export function observeJournal(
  previous: JournalMemory,
  panes: ReturnType<typeof processJournal>["panes"],
  now: number,
  submittedAt?: number,
  attempt?: number,
): JournalMemory {
  const starts = new Map<string, number>();
  const restarted =
    attempt !== undefined && previous.attempt !== undefined && attempt !== previous.attempt;
  for (const { name, state } of panes) {
    if (isStarting(state)) {
      const server = name === "dev:server";
      const observed = previous.starts.get(name);
      const start = state === "preparing" ? submittedAt : server ? attempt : undefined;
      starts.set(
        name,
        server && restarted && state !== "preparing"
          ? attempt
          : Math.min(observed ?? now, start ?? now),
      );
    }
  }
  const offsets = new Map(previous.offsets);
  for (const name of offsets.keys()) {
    if (
      !panes.some((pane) => pane.name === name) ||
      (restarted && name === "dev:server") ||
      (starts.has(name) && !previous.starts.has(name))
    ) {
      offsets.delete(name);
    }
  }
  if (
    previous.attempt === attempt &&
    offsets.size === previous.offsets.size &&
    starts.size === previous.starts.size &&
    [...starts].every(([name, time]) => previous.starts.get(name) === time)
  )
    return previous;
  const snapshots = new Map([...previous.snapshots].filter(([name]) => offsets.has(name)));
  return { starts, offsets, snapshots, attempt };
}
