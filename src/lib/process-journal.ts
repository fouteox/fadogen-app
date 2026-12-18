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
    working: state === "starting" || state === "preparing" || state === "compiling",
    canControl: !!active && state !== "paused" && (!server || rows.length > 1),
  };
}
