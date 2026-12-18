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
}

// Keep an observed attempt across preparation, compilation and port binding.
// The supervisor has no timestamp for work already running on page entry.
export function observeJournal(
  previous: JournalMemory,
  panes: ReturnType<typeof processJournal>["panes"],
  now: number,
  submittedAt?: number,
): JournalMemory {
  const starts = new Map<string, number>();
  for (const { name, state } of panes) {
    if (isStarting(state)) {
      starts.set(
        name,
        previous.starts.get(name) ?? (state === "preparing" ? submittedAt : undefined) ?? now,
      );
    }
  }
  const offsets = new Map(previous.offsets);
  for (const name of offsets.keys()) {
    if (
      !panes.some((pane) => pane.name === name) ||
      (starts.has(name) && !previous.starts.has(name))
    ) {
      offsets.delete(name);
    }
  }
  if (
    offsets.size === previous.offsets.size &&
    starts.size === previous.starts.size &&
    [...starts].every(([name, time]) => previous.starts.get(name) === time)
  )
    return previous;
  const snapshots = new Map([...previous.snapshots].filter(([name]) => offsets.has(name)));
  return { starts, offsets, snapshots };
}
