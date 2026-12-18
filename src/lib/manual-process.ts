import type { ManualProcess, ProcessView } from "@/bindings";
import { parsePort } from "./port-input";
import { canStartProcess } from "./project-workspace";

export interface ProcessDraft {
  name: string;
  command: string;
  port: string;
  serves_domain: boolean;
}

export function manualProcessEdit(
  draft: ProcessDraft,
  original?: ManualProcess,
  views?: ProcessView[],
) {
  const process: ManualProcess = {
    name: draft.name.trim(),
    command: draft.command.trim(),
    port: parsePort(draft.port),
    serves_domain: draft.serves_domain,
  };
  const invalidPort = (draft.port !== "" || process.serves_domain) && process.port === null;
  const unchanged =
    !invalidPort &&
    original?.name === process.name &&
    original.command === process.command &&
    original.port === process.port &&
    original.serves_domain === process.serves_domain;
  const view = views?.find((row) => row.name === original?.name);
  // Replacing an entry drops the supervisor record under its previous name.
  const stopsProcess =
    !!original && !unchanged && (!views || (!!view && !canStartProcess(view.status.state)));
  return { process, invalidPort, unchanged, stopsProcess };
}

export function manualProcessIssue({ process, invalidPort }: ReturnType<typeof manualProcessEdit>) {
  if (!process.name) return { field: "name", reason: "required" } as const;
  if (process.name.startsWith("dev:") || /\p{Cc}/u.test(process.name))
    return { field: "name", reason: "reserved" } as const;
  if (!process.command) return { field: "command", reason: "required" } as const;
  if (invalidPort) return { field: "port", reason: "port" } as const;
}
