import { developmentIssue } from "@/lib/development";
import { useEffect, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useMutationState, useQuery } from "@tanstack/react-query";
import { ArrowUpRight, Play, Settings2 } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "sonner";
import type { Project } from "@/types";
import {
  useManualProcesses,
  useNativeOctaneState,
  useProcessAction,
  useProjectProcesses,
  useRestartNativeOctane,
} from "@/hooks/queries/use-projects";
import { useTunnelState } from "@/hooks/queries/use-tunnels";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { usePolledModeStatus, useProjectContainerState } from "@/hooks/queries/use-mode";
import { projectQueries } from "@/lib/queries/projects";
import { projectKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";
import { membersOwedTheirData } from "@/lib/copy-due";
import { unitRoleLabel } from "@/lib/units";
import { cn, getErrorMessage } from "@/lib/utils";
import { readProjectSpace, saveProjectSpace } from "@/lib/project-space";
import { isServedByPhp } from "@/lib/project-server";
import { projectLinks } from "@/lib/project-list";
import { nativeControls, podJournal, projectIndicator } from "@/lib/project-controls";
import { projectProcesses, type ProjectSpace } from "@/lib/project-workspace";
import { useProjectBack } from "./use-project-return";
import { Toolbar } from "@/components/toolbar";
import { Button } from "@/components/ui/button";
import { Dialog, DialogTitle, DialogContent } from "@/components/ui/dialog";
import { LogsViewer } from "@/components/logs-viewer";
import { JournalTabs, ProjectProcesses, useProcessJournal } from "./process-journal";
import { ProjectContainerSection } from "@/components/project-container-section";
import {
  CopyButton,
  StateIcon,
  WorkspaceDialogTrigger,
  type IndicatorState,
} from "./workspace-controls";
import { ProjectProduction } from "./project-production";
import { ProjectOptions } from "./project-options";
import { ProjectAddress } from "./project-address";

interface WorkspaceProps {
  project: Project;
  space?: ProjectSpace;
  siteId?: string;
  onSiteChange?: (id: string) => void;
  onChange: (space: ProjectSpace) => void;
}

export function ProjectWorkspace(props: WorkspaceProps) {
  return props.project.mode === "container" ? (
    <ContainerWorkspace {...props} />
  ) : (
    <NativeWorkspace {...props} />
  );
}

function NativeWorkspace(props: WorkspaceProps) {
  const { project } = props;
  const { id } = project;
  const { t } = useTranslation();
  const processes = useProjectProcesses(id);
  const manual = useManualProcesses(id);
  const action = useProcessAction(id);
  const last = useMutationState({
    filters: { mutationKey: projectKeys.processes(id) },
    select: (mutation) => mutation.state,
  }).at(-1);
  const pending = last?.status === "pending";
  const request = last?.variables as { start: boolean; name: string | null } | undefined;
  const change = (start: boolean, name: string | null = null) => action.mutate({ start, name });
  const projects = useQuery({ ...projectQueries.list(), enabled: isServedByPhp(project) });
  const plan = isServedByPhp(project)
    ? projects.data?.find((entry) => entry.id === id)?.development
    : undefined;
  const processesView = projectProcesses(
    project,
    processes.data ?? [],
    manual.data ?? [],
    isServedByPhp(project) && projects.isSuccess ? (plan?.tools ?? []) : undefined,
  );
  const { rows, live, details } = processesView;
  const preparing =
    pending &&
    request?.start &&
    (!request.name || request.name === "dev:server") &&
    rows.some((row) => row.name === "dev:server" && row.status.state !== "running");
  const octane = useNativeOctaneState(id);
  const restart = useRestartNativeOctane();
  const versions = usePhpVersions(isServedByPhp(project));
  const { state, phpState, startAction, showStartAll } = nativeControls({
    project,
    processes: processesView,
    versions: versions.isSuccess ? versions.data : undefined,
    octane: octane.data,
    available: processes.isSuccess && (project.manual_port === null || manual.isSuccess),
    preparing,
  });
  const start =
    startAction === "octane"
      ? () => restart.mutate(id)
      : startAction === "processes"
        ? () => change(true)
        : undefined;
  const journal = useProcessJournal(
    { project, rows, details, phpState, preparing },
    last?.submittedAt,
  );
  const busy = pending || restart.isPending;
  const php = isServedByPhp(project);
  return (
    <Workspace
      {...props}
      state={state}
      start={
        startAction === "octane" && phpState === "exited" && journal.selected?.name === "dev:php"
          ? undefined
          : start
      }
      stop={live && !php ? () => change(false) : undefined}
      stopLabel={t("Stop all")}
      startLabel={
        startAction === "octane"
          ? t("Start {{name}}", { name: "Octane" })
          : rows.length > 1 || live
            ? t("Start all")
            : t("Start")
      }
      busy={busy}
      ready={state === "running"}
    >
      {plan && plan.issues.length > 0 && (
        <details className="mx-6 mb-2 max-h-32 shrink-0 overflow-y-auto rounded-lg bg-muted px-3 py-2 text-[13px]">
          <summary className="cursor-pointer font-medium">
            {t("Development settings to check")} ({plan.issues.length})
          </summary>
          <ul className="mt-1 list-disc space-y-1 pl-4 text-muted-foreground">
            {plan.issues.map((issue) => (
              <li key={issue}>{developmentIssue(t, issue, project.local_url)}</li>
            ))}
          </ul>
        </details>
      )}
      {live && startAction === "processes" && (
        <p className="px-6 pb-2 text-[13px] text-muted-foreground">
          {t("Running processes will stay active.")}
        </p>
      )}
      {(showStartAll || (php && live)) && (
        <div className="flex items-center gap-2 px-6 pb-2 text-[13px]">
          <span className="mr-auto" role="status">
            {live && showStartAll ? t("Running processes will stay active.") : t("Processes")}
          </span>
          {php && live && (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => change(false)}>
              {t("Stop processes")}
            </Button>
          )}
          {showStartAll && (
            <Button size="sm" variant="outline" disabled={busy} onClick={() => change(true)}>
              {php
                ? live
                  ? t("Start remaining processes")
                  : t("Start processes")
                : t("Start all")}
            </Button>
          )}
        </div>
      )}
      <ProjectProcesses
        journal={journal}
        octane={octane.data}
        restartOctane={startAction === "octane" ? start : undefined}
        project={project}
        details={details}
        add={manual.isPending ? undefined : manual.data?.length === 0}
        rows={rows}
        phpState={phpState}
        busy={busy}
        error={
          processes.error ??
          manual.error ??
          (isServedByPhp(project) ? projects.error : null) ??
          last?.error ??
          restart.error ??
          octane.error
        }
        change={change}
      />
    </Workspace>
  );
}

function ContainerWorkspace(props: WorkspaceProps) {
  const { project } = props;
  const { t } = useTranslation();
  const status = usePolledModeStatus();
  const { stateQuery, mutation, busy } = useProjectContainerState(project.id);
  const [selected, select] = useState<string>();
  const [offsets] = useState(() => new Map<string, number>());
  const [showDetails, setDetails] = useState(false);
  const recorded = stateQuery.data;
  const { units, active, state } = podJournal(
    status?.units ?? null,
    recorded?.identity,
    selected,
    recorded?.applicationReady,
  );
  const panes = units.map((item) => ({ ...item, label: unitRoleLabel(t, item.role) }));
  const owed = membersOwedTheirData(project.mode, recorded?.copyDue ?? null);
  const controls = (
    <Dialog open={showDetails} onOpenChange={setDetails}>
      <WorkspaceDialogTrigger
        render={
          <Button size="sm" variant="ghost" className="ml-auto">
            <Settings2 />
            {t("Pod")}
          </Button>
        }
      />
      <DialogContent>
        <DialogTitle>{t("Project settings")}</DialogTitle>
        <ProjectContainerSection projectId={project.id} mode={project.mode} />
      </DialogContent>
    </Dialog>
  );
  return (
    <Workspace
      {...props}
      state={state === "failed" ? "exited" : state === "served" ? "running" : state}
      ready={state === "running"}
      busy={busy || !stateQuery.isSuccess}
      start={
        !recorded?.switchedOn
          ? () => (owed.length ? setDetails(true) : mutation.mutate("switchOn"))
          : undefined
      }
      stop={recorded?.switchedOn ? () => mutation.mutate("switchOff") : undefined}
    >
      {(stateQuery.error || mutation.error) && (
        <p role="alert" className="px-6 py-2 text-sm text-destructive">
          {getErrorMessage(stateQuery.error ?? mutation.error, t("Operation failed"))}
        </p>
      )}
      {(owed.length > 0 || recorded?.carriesSchemaDump) && (
        <button
          className="mx-6 mb-3 rounded-lg bg-warning/10 p-2 text-left text-sm text-warning"
          onClick={() => setDetails(true)}
        >
          {owed.length
            ? t("Some data still needs to be copied. Review the pod.")
            : t("This project uses a schema dump. Review the pod.")}
        </button>
      )}
      {active ? (
        <JournalTabs panes={panes} selected={active.name} onSelect={select} tools={controls}>
          <UnitJournal service={active.name} state={active.state} offsets={offsets} />
        </JournalTabs>
      ) : (
        <div className="flex items-center border-t px-6 py-3 text-sm">
          {t("No pod observed")}
          {controls}
        </div>
      )}
    </Workspace>
  );
}

function UnitJournal({
  service,
  state,
  offsets,
}: {
  service: string;
  state: IndicatorState;
  offsets: Map<string, number>;
}) {
  const { t } = useTranslation();
  const { data, error } = useQuery(modeQueries.unitLogs(service));
  return (
    <>
      <div className="flex items-center gap-2 border-b px-6 py-1.5 text-[13px]">
        <StateIcon state={state} />
        {state === "running" ? t("Running") : state === "exited" ? t("Failed") : t("Stopped")}
        <span className="flex-1" />
        <CopyButton text={data?.join("\n") ?? ""} label={t("Copy logs")} />
      </div>
      {error ? (
        <p role="alert" className="px-6 py-3 text-sm text-destructive">
          {getErrorMessage(error, t("The logs could not be read"))}
        </p>
      ) : (
        <LogsViewer embedded logs={data ?? []} position={{ name: service, offsets }} />
      )}
    </>
  );
}

function Workspace({
  project,
  space,
  siteId,
  onSiteChange,
  onChange,
  state,
  start,
  stop,
  startLabel,
  stopLabel,
  busy,
  ready,
  children,
}: WorkspaceProps & {
  state: IndicatorState;
  start?: () => void;
  stop?: () => void;
  startLabel?: string;
  stopLabel?: string;
  busy: boolean;
  ready: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const back = useProjectBack(project.id);
  const [initial] = useState(() => readProjectSpace(project.id));
  const active = space ?? initial;
  useEffect(() => {
    saveProjectSpace(project.id, active);
  }, [project.id, active]);
  const [sharing, setSharing] = useState(false);
  const [actions, setActions] = useState<HTMLDivElement | null>(null);
  const development = active === "development";
  const tunnel = useTunnelState(project.id);
  const links = projectLinks(project.id, useCurrentTeam()?.deploymentSites);
  const open = () =>
    void openUrl(project.local_url).catch(() => toast.error(t("Failed to open URL")));
  const opening = ready || !start || state === "starting" || state === "preparing";
  const choices = [
    {
      id: "development",
      label: t("Development"),
      icon: state,
    },
    {
      id: "production",
      label: t("Production"),
      icon: projectIndicator(links.state),
    },
  ] as const;
  return (
    <div className="flex min-w-0 flex-1 flex-col">
      <Toolbar
        title={project.name}
        onBack={back}
        center={
          <div
            role="radiogroup"
            aria-label={t("Project view")}
            className="flex rounded-full border bg-muted/40 p-0.5"
          >
            {choices.map(({ id, label, icon }) => (
              <label
                key={id}
                className={cn(
                  "relative flex h-7 cursor-pointer items-center justify-center gap-1.5 rounded-full px-2.5 text-[13px] has-focus-visible:outline-2",
                  active === id
                    ? "bg-background font-semibold shadow-sm dark:bg-muted"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <input
                  type="radio"
                  name="project-space"
                  className="sr-only"
                  checked={active === id}
                  onChange={() => {
                    setSharing(false);
                    onChange(id);
                  }}
                />
                <StateIcon state={icon} />
                {id === "development" && tunnel.status === "running" && (
                  <StateIcon state="shared" />
                )}
                {label}
                {id === "production" && links.pendingDomains && (
                  <span className="sr-only">{links.pendingDomains.join(", ")}</span>
                )}
              </label>
            ))}
          </div>
        }
        actions={
          <div ref={setActions} className="flex w-fit items-center justify-end gap-2">
            {development && (
              <>
                {stop && (
                  <Button
                    variant="outline"
                    className="rounded-full text-[13px]"
                    disabled={busy}
                    onClick={stop}
                  >
                    {stopLabel ?? t("Stop pod")}
                  </Button>
                )}
                <Button
                  variant={sharing ? "outline" : "default"}
                  className="rounded-full text-[13px] font-semibold"
                  disabled={opening ? !ready : busy}
                  onClick={opening ? open : start}
                >
                  {opening ? (
                    <>
                      <ArrowUpRight />
                      {t("Open site")}
                    </>
                  ) : (
                    <>
                      <Play />
                      {startLabel ?? t("Start pod")}
                    </>
                  )}
                </Button>
              </>
            )}
          </div>
        }
      />
      {development ? (
        <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
          <div className="shrink-0 space-y-2.5 px-6 py-3.5">
            <ProjectAddress
              setup={sharing}
              onSetup={setSharing}
              project={project}
              ready={ready}
              serverStopped={state === "stopped"}
              open={open}
            />
            <ProjectOptions project={project} />
          </div>
          {children}
        </div>
      ) : (
        <ProjectProduction
          project={project}
          actions={actions}
          siteId={siteId}
          onSiteChange={onSiteChange}
        />
      )}
    </div>
  );
}
