import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Link } from "@tanstack/react-router";
import { useIsMutating, useQueryClient } from "@tanstack/react-query";
import { Tabs } from "@base-ui/react/tabs";
import { Plus, Terminal } from "lucide-react";

import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogTitle, DialogTrigger } from "@/components/ui/dialog";
import { ManualProcesses } from "@/components/manual-processes";
import { useJournalReader } from "./use-journal-reader";
import { LogsViewer } from "@/components/logs-viewer";
import {
  CopyButton,
  StateIcon,
  type IndicatorState,
} from "@/components/projects/workspace-controls";
import { projectKeys } from "@/lib/query-keys";
import { canStartProcess } from "@/lib/project-workspace";
import { processJournal, type JournalInput } from "@/lib/process-journal";
import { cn, getErrorMessage } from "@/lib/utils";

type Pane = { name: string; label: string; state: IndicatorState };
export function JournalTabs({
  panes,
  selected,
  onSelect,
  tools,
  children,
}: {
  panes: Pane[];
  selected: string;
  onSelect: (name: string) => void;
  tools?: ReactNode;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  return (
    <Tabs.Root className="flex min-h-52 flex-1 flex-col" value={selected} onValueChange={onSelect}>
      <div className="flex shrink-0 items-center gap-1 border-y bg-sidebar px-3 py-1">
        <Tabs.List
          activateOnFocus
          aria-label={t("Processes")}
          className="flex min-w-0 items-center gap-1 overflow-x-auto py-0.5"
        >
          {panes.map(({ name, label, state }) => (
            <Tabs.Tab
              key={name}
              value={name}
              title={label}
              className="flex h-7 shrink-0 items-center gap-1.5 rounded-md px-2.5 text-[13px] text-muted-foreground hover:bg-muted/60 focus-visible:outline-2 focus-visible:-outline-offset-2 data-active:bg-muted data-active:font-medium data-active:text-foreground forced-colors:data-active:underline forced-colors:data-active:decoration-2 forced-colors:data-active:underline-offset-4"
            >
              <StateIcon state={state} />
              <span className="max-w-48 truncate">{label}</span>
            </Tabs.Tab>
          ))}
        </Tabs.List>
        {tools}
      </div>
      <Tabs.Panel
        key={selected}
        value={selected}
        className="flex min-h-0 flex-1 flex-col focus-visible:outline-2 focus-visible:-outline-offset-2"
      >
        {children}
      </Tabs.Panel>
    </Tabs.Root>
  );
}

function Elapsed({ start }: { start?: number }) {
  const [since] = useState(() => start || Date.now());
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, []);
  const seconds = Math.max(0, Math.floor((now - since) / 1000));
  return (
    <span className="tabular-nums">
      {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}
    </span>
  );
}

function ProcessManager({ id, add }: { id: string; add: boolean | undefined }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const client = useQueryClient();
  const edits = { mutationKey: projectKeys.manual(id) };
  const writing = useIsMutating(edits) > 0;
  return (
    <Dialog
      open={open}
      onOpenChange={(next, details) => {
        // Escape can arrive before the first pending render.
        if (!next && client.isMutating(edits)) details.cancel();
        else setOpen(next);
      }}
    >
      <DialogTrigger
        render={
          <Button
            size="icon-sm"
            variant="ghost"
            disabled={add === undefined}
            title={t("Manage processes")}
            aria-label={t("Manage processes")}
          >
            <Plus />
          </Button>
        }
      />
      <DialogContent showCloseButton={!writing}>
        <DialogTitle>{t("Manage processes")}</DialogTitle>
        <ManualProcesses id={id} add={add} onDismiss={() => setOpen(false)} />
      </DialogContent>
    </Dialog>
  );
}

export interface ProcessPanelProps extends JournalInput {
  busy: boolean;
  error: unknown;
  change: (start: boolean, name?: string) => void;

  add: boolean | undefined;

  startedAt?: number;
}
export function ProjectProcesses({
  project,
  rows,
  details,
  add,
  change,
  busy,
  error,
  preparing,
  startedAt,
  phpState,
}: ProcessPanelProps) {
  const { t } = useTranslation();
  const [chosen, setChosen] = useState<string>();

  const label = (name: string) =>
    name === "dev:server"
      ? t("Server")
      : name === "dev:queue"
        ? t("Queue worker")
        : name === "dev:vite"
          ? "Vite"
          : name;
  const { panes, selected, active, server, output, state, progress, problem, working, canControl } =
    processJournal({ project, rows, details, phpState, preparing }, chosen);
  const [offsets] = useState(() => new Map<string, number>());
  const reader = useJournalReader(output, active?.name);
  const tabs = panes.map((pane) => ({
    ...pane,
    label: pane.name === "dev:php" ? (project.octane ? "Octane" : "PHP") : label(pane.name),
  }));
  const status = {
    running: t("Ready"),
    starting: t("Starting"),
    paused: t("Paused while sharing"),
    stopped: t("Stopped"),
    preparing: t("Getting tools and dependencies ready…"),
    compiling: t("Compiling"),
    exited: problem
      ? details.errors > 1
        ? t("Compilation failed with {{total}} errors", { total: details.errors })
        : t("Compilation failed")
      : t("Failed"),
    unknown: t("Unknown"),
  }[state];
  const manage = <ProcessManager id={project.id} add={add} />;
  return (
    <>
      {error != null && (
        <p
          role="alert"
          className="mx-6 mb-3 max-h-28 overflow-auto rounded-lg bg-destructive/10 p-3 text-sm wrap-anywhere text-destructive"
        >
          {getErrorMessage(error, t("An error occurred. Please try again."))}
        </p>
      )}
      {selected ? (
        <JournalTabs panes={tabs} selected={selected.name} onSelect={setChosen} tools={manage}>
          <div className="shrink-0 border-b px-6 py-1.5 text-[13px]">
            <div className="flex min-h-8 items-center gap-2">
              <div
                role="status"
                className={cn(
                  "flex min-w-0 items-center gap-1.5 font-medium",
                  working && "text-info",
                  state === "running" && "text-success",
                  state === "exited" && "text-destructive",
                )}
              >
                <span aria-hidden>
                  <StateIcon state={state} />
                </span>
                {status}
              </div>
              {progress && <span>{t("{{done}} of {{total}} steps", progress)}</span>}
              {server && state === "running" && details.duration && (
                <span className="truncate text-muted-foreground">
                  {t("Compiled in {{duration}}", { duration: details.duration })}
                </span>
              )}
              <div className="ml-auto flex items-center gap-1">
                {working && <Elapsed start={startedAt} />}
                {output.length > 0 && (
                  <CopyButton label={t("Copy logs")} text={reader.visible.join("\n")} />
                )}
                {active && canControl && (
                  <Button
                    size="sm"
                    variant="ghost"
                    className="max-w-56 text-[13px]"
                    disabled={busy}
                    onClick={() => change(canStartProcess(active.status.state), active.name)}
                  >
                    <span className="truncate">
                      {canStartProcess(active.status.state)
                        ? server
                          ? t("Start server")
                          : t("Start {{name}}", { name: label(selected.name) })
                        : server
                          ? t("Stop server")
                          : t("Stop {{name}}", { name: label(selected.name) })}
                    </span>
                  </Button>
                )}
              </div>
            </div>
            {working && (
              <div className="space-y-2 py-2">
                <div
                  role="progressbar"
                  aria-label={status}
                  aria-valuenow={progress?.done}
                  aria-valuemax={progress?.total}
                  className="h-1.5 overflow-hidden rounded-full bg-muted"
                >
                  <div
                    className={cn(
                      "h-full rounded-full bg-info",
                      !progress &&
                        "w-1/3 motion-reduce:w-full motion-reduce:opacity-50 motion-safe:animate-[project-progress_1.6s_ease-in-out_infinite_alternate]",
                    )}
                    style={
                      progress ? { width: (progress.done / progress.total) * 100 + "%" } : undefined
                    }
                  />
                </div>
                {server && details.activity && (
                  <p className="truncate text-muted-foreground">{details.activity}</p>
                )}
              </div>
            )}
            {server && state === "stopped" && output.length === 0 && (
              <ol className="grid grid-cols-4 gap-2 pb-2 pt-1 text-[13px] text-muted-foreground">
                {[t("Tools"), t("Dependencies"), t("Build"), t("Start")].map((step, i) => (
                  <li className="border-t-4 border-muted pt-1" key={step}>
                    {i + 1}. {step}
                  </li>
                ))}
              </ol>
            )}
            {problem && (
              <div role="alert" className="flex items-center justify-between gap-2 pb-1">
                <div className="min-w-0">
                  <p className="line-clamp-2 wrap-anywhere">{problem.message}</p>
                  <code className="block truncate text-xs text-info">{problem.location}</code>
                  {details.watching && (
                    <p className="text-muted-foreground">{t("Save the file to rebuild.")}</p>
                  )}
                </div>
                {problem.location && (
                  <CopyButton label={t("Copy location")} text={problem.location} showLabel />
                )}
              </div>
            )}
            {active?.status.state === "exited" && !problem && (
              <p className="max-h-20 overflow-y-auto wrap-anywhere text-destructive">
                {active.status.reason}
              </p>
            )}
            {state === "paused" && (
              <p className="text-muted-foreground">{t("Vite resumes when sharing stops.")}</p>
            )}
          </div>
          {active ? (
            <LogsViewer
              logs={reader.visible}
              region={reader.region}
              position={{ name: active.name, offsets }}
              embedded
              empty={
                server && state === "stopped"
                  ? t("Start the project to prepare its tools and follow the build here.")
                  : undefined
              }
            />
          ) : (
            <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center text-sm">
              <Terminal className="size-6 text-muted-foreground" />
              {!project.octane && phpState !== "running" ? (
                <Link className="text-info underline underline-offset-4" to="/php">
                  {t("Check PHP-FPM in PHP")}
                </Link>
              ) : (
                <p>
                  {project.octane
                    ? t("Laravel Octane")
                    : t("Served from the PHP-FPM of its version")}
                </p>
              )}
              <p className="max-w-sm text-muted-foreground">
                {t("Add a process to follow its output here.")}
              </p>
              {rows.length > 0 && (
                <div className="flex flex-wrap justify-center gap-2">
                  {rows.map((row) => (
                    <Button
                      variant="outline"
                      size="sm"
                      key={row.name}
                      onClick={() => setChosen(row.name)}
                    >
                      <span className="max-w-52 truncate">{label(row.name)}</span>
                    </Button>
                  ))}
                </div>
              )}
            </div>
          )}
          {reader.resume && (
            <Button
              className="self-center text-[13px]"
              size="sm"
              variant="outline"
              onClick={reader.resume}
            >
              {t("Show latest logs")}
            </Button>
          )}
        </JournalTabs>
      ) : (
        <div className="flex items-center gap-1 px-6">
          {t("Processes")}
          {manage}
        </div>
      )}
    </>
  );
}
