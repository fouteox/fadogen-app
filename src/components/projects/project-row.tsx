import { useRef, type MouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { useIsMutating, useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ChevronRight, CodeXml, Monitor, Server, Play, Square, TriangleAlert } from "lucide-react";
import { toast } from "sonner";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { processLabel } from "@/lib/development";
import type { ProjectListEntry_Serialize, Status } from "@/bindings";

import { StateIcon } from "@/components/projects/workspace-controls";
import { GoIcon, PhpIcon, RustIcon } from "@/components/icons";
import { Button, buttonVariants } from "@/components/ui/button";
import { usePolledModeStatus, useProjectContainerState } from "@/hooks/queries/use-mode";
import {
  useNativeOctaneState,
  useProcessAction,
  useRestartNativeOctane,
} from "@/hooks/queries/use-projects";
import { useTunnelState } from "@/hooks/queries/use-tunnels";

import {
  phpRowState,
  canStartPod,
  octaneRowState,
  rowActions,
  podRowState,
  processRowState,
  type ProjectLinks,
  type RowState,
} from "@/lib/project-list";
import { isServedByPhp } from "@/lib/project-server";
import { phpQueries } from "@/lib/queries/php";
import { projectKeys } from "@/lib/query-keys";
import { cn, getErrorMessage } from "@/lib/utils";

interface ProjectRowProps {
  project: ProjectListEntry_Serialize;
  activeTools?: string[];
  links: ProjectLinks;
  activity?: Status;
  activityAvailable: boolean;
}

export function ProjectRow(props: ProjectRowProps) {
  const { project } = props;
  if (project.mode === "container") return <PodRow {...props} />;
  if (!isServedByPhp(project)) return <ProcessRow {...props} />;
  if (project.octane) return <OctaneRow {...props} />;
  return <PhpRow {...props} />;
}

function ProcessRow(props: ProjectRowProps) {
  const { project, activity, activityAvailable } = props;
  const action = useProcessAction(project.id);
  const pending = useIsMutating({ mutationKey: projectKeys.processes(project.id) }) > 0;
  const state = processRowState(activity, activityAvailable);
  return (
    <Row
      {...props}
      state={state}
      pending={pending}
      error={action.error}
      start={() => action.mutate({ start: true, name: null })}
      stop={() => action.mutate({ start: false, name: null })}
    />
  );
}

function PhpRow(props: ProjectRowProps) {
  const php = useQuery(phpQueries.versions());
  return <PhpToolsRow {...props} state={phpRowState(props.project, php.data)} />;
}

function OctaneRow(props: ProjectRowProps) {
  const { data } = useNativeOctaneState(props.project.id);
  const restart = useRestartNativeOctane();
  return (
    <PhpToolsRow
      {...props}
      state={octaneRowState(data)}
      pending={restart.isPending}
      error={restart.error}
      start={() => restart.mutate(props.project.id)}
    />
  );
}

function PhpToolsRow(props: RowProps) {
  const { project, activeTools = [], activityAvailable } = props;
  const { t } = useTranslation();
  const action = useProcessAction(project.id);
  const pending = useIsMutating({ mutationKey: projectKeys.processes(project.id) }) > 0;
  const tools = project.development?.tools ?? [];
  const live = activeTools.length > 0;
  const label = live
    ? t("Stop processes for {{name}}", { name: project.name })
    : t("Start processes for {{name}}", { name: project.name });
  const names = (live ? activeTools : tools).map((name) => processLabel(t, name)).join(", ");
  const control =
    live || tools.length ? (
      <Tooltip>
        <TooltipTrigger
          render={<Button size="sm" variant="ghost" className="gap-1.5 px-2" />}
          disabled={pending || !activityAvailable || props.pending}
          aria-label={label}
          onClick={() => action.mutate({ start: !live, name: null })}
        >
          {live ? <Square className="size-3 fill-current" /> : <Play className="size-3.5" />}
          {t("Processes")}
        </TooltipTrigger>
        <TooltipContent>
          {label} · {names}
        </TooltipContent>
      </Tooltip>
    ) : null;
  return <Row {...props} toolControl={control} error={action.error ?? props.error} />;
}

function PodRow(props: ProjectRowProps) {
  const status = usePolledModeStatus();
  const { stateQuery, mutation, busy } = useProjectContainerState(props.project.id);
  const recorded = stateQuery.data;
  // A start may copy outstanding data. Keep that gesture with its notice in the project.
  const canStart = canStartPod(recorded);
  return (
    <Row
      {...props}
      state={podRowState(status?.units ?? null, recorded?.identity, recorded?.applicationReady)}
      pending={busy}
      error={mutation.error}
      start={canStart ? () => mutation.mutate("switchOn") : undefined}
      stop={recorded?.switchedOn ? () => mutation.mutate("switchOff") : undefined}
    />
  );
}

const linkStyle =
  "rounded-md hover:bg-foreground/5 focus-visible:outline-2 focus-visible:outline-ring";

interface RowProps extends ProjectRowProps {
  toolControl?: React.ReactNode;
  state: RowState;
  pending?: boolean;
  error?: unknown;
  start?: () => void;
  stop?: () => void;
}

function Row({ project, links, state, pending, error, start, stop, toolControl }: RowProps) {
  const { t } = useTranslation();
  const sharing = useTunnelState(project.id).status === "running";
  const [Icon, language, size] = (
    {
      php: [PhpIcon, "PHP", "size-9 dark:fill-[#a9ace0]"],
      "laravel-rust": [RustIcon, "Rust", "size-6.5"],
      "laravel-go": [GoIcon, "Go", "size-9"],
      custom: [CodeXml, t("Custom"), "size-6 text-muted-foreground"],
    } as const
  )[project.server];
  const params = { id: project.id };
  const development = useRef<HTMLAnchorElement>(null);
  function run(event: MouseEvent, action: () => void) {
    // The activated button may disappear or become disabled before the next poll.
    if (event.detail === 0) development.current?.focus();
    action();
  }
  const {
    displayState,
    primary,
    stop: showStop,
    openDisabled,
  } = rowActions(state, !!pending, !!start, !!stop);
  const [indicator, label, tone] = (
    {
      running: ["running", t("Running"), "text-success"],
      served: [null, t("Ready"), "text-muted-foreground hover:text-foreground"],
      preparing: ["preparing", t("Preparing"), "text-info"],
      starting: ["starting", t("Starting"), "text-info"],
      stopped: ["stopped", t("Stopped"), "text-muted-foreground"],
      failed: ["exited", t("Failed"), "text-destructive"],
      unknown: ["unknown", t("Status unavailable"), "text-muted-foreground"],
    } as const
  )[displayState];
  const production = {
    unknown: t("Status unavailable"),
    none: t("No server linked"),
    removing: [t("Removal pending"), links.pendingDomains?.join(", ")].filter(Boolean).join(" · "),
    linked: links.domains.join(", "),
  }[links.state];
  return (
    <li
      data-project={project.id}
      className="grid grid-cols-1 items-center gap-x-3 gap-y-1 px-4 py-2 @min-[26rem]/projects:grid-cols-2 @min-[38rem]/projects:grid-cols-[minmax(0,1fr)_minmax(0,1.25fr)_14.25rem]"
    >
      <Link
        data-target="project"
        to="/projects/$id"
        params={params}
        title={project.name}
        className={cn(linkStyle, "group flex min-w-0 items-center gap-2 p-1")}
      >
        <span title={language} className="grid size-10 shrink-0 place-items-center">
          <Icon
            role="img"
            aria-label={language}
            className={size}
            preserveAspectRatio="xMidYMid meet"
          />
        </span>
        <span className="min-w-0">
          <span className="flex items-center gap-1.5">
            <strong className="truncate text-sm font-semibold group-focus-visible:whitespace-normal group-focus-visible:wrap-anywhere">
              {project.name}
            </strong>
            {sharing && (
              <span
                title={t("Shared publicly")}
                className="shrink-0 text-xs text-violet-700 dark:text-violet-300"
              >
                {t("Shared")}
              </span>
            )}
          </span>
          <span className="sr-only">{project.local_url}</span>
          <span
            aria-hidden
            title={project.local_url}
            className="truncate-start text-xs text-muted-foreground group-focus-visible:whitespace-normal group-focus-visible:wrap-anywhere group-focus-visible:[direction:ltr]"
          >
            {project.local_url.replace(/^https?:\/\//i, "")}
          </span>
        </span>
      </Link>
      <div className="min-w-0">
        <Link
          data-target="development"
          to="/projects/$id"
          params={params}
          ref={development}
          title={`${project.name} · ${t("Development")} · ${label}`}
          search={{ space: "development" }}
          className={cn(linkStyle, "flex min-h-6 items-center gap-x-2 px-1 text-[0.8125rem]", tone)}
        >
          <span className="sr-only">
            {project.name} · {t("Development")}
          </span>
          <span className="inline-flex min-w-0 items-center gap-1.5">
            <span aria-hidden className="shrink-0">
              {indicator ? <StateIcon state={indicator} /> : <Monitor className="size-3.5" />}
            </span>
            <span className="truncate">{label}</span>
            <ChevronRight className="size-3 shrink-0 text-muted-foreground" />
          </span>
          {!!project.development?.issues.length && (
            <span
              className="inline-flex items-center gap-1 text-xs text-warning"
              title={t("Development settings to check")}
            >
              <TriangleAlert className="size-3.5" aria-hidden />
              <span className="sr-only">{t("Development settings to check")}</span>
              {project.development.issues.length}
            </span>
          )}
          {(pending || state === "starting") && (
            <span
              aria-hidden
              className="h-1 min-w-8 max-w-24 flex-1 overflow-hidden rounded-full bg-muted"
            >
              <span className="block h-full project-progress-indeterminate rounded-full bg-info" />
            </span>
          )}
        </Link>
        <Link
          data-target="production"
          to="/projects/$id"
          params={params}
          search={{ space: "production" }}
          title={production}
          className={cn(
            linkStyle,
            "flex min-h-6 items-center gap-1.5 px-1 text-xs text-muted-foreground hover:text-foreground",
          )}
        >
          <span className="sr-only">
            {project.name} · {t("Production")}
          </span>
          <Server className="size-3.5 shrink-0" />
          <span className="truncate">{production}</span>
          <ChevronRight className="size-3 shrink-0" />
        </Link>
      </div>
      <div className="flex flex-wrap justify-end gap-1 @max-[38rem]/projects:col-span-full">
        {toolControl}
        {showStop && stop && (
          <Button
            size="sm"
            variant="ghost"
            disabled={pending}
            title={t("Stop {{service}}", { service: project.name })}
            aria-label={t("Stop {{service}}", { service: project.name })}
            onClick={(event) => run(event, stop)}
          >
            {t("Stop")}
          </Button>
        )}
        {primary === "open" ? (
          <Button
            size="sm"
            variant="outline"
            className="w-28"
            disabled={openDisabled}
            onClick={() =>
              openUrl(project.local_url).catch((err) =>
                toast.error(getErrorMessage(err, t("Failed to open URL"))),
              )
            }
          >
            {t("Open site")}
            <span className="sr-only"> {project.name}</span>
          </Button>
        ) : start && primary === "start" ? (
          <Button
            size="sm"
            variant="outline"
            className="w-28"
            disabled={pending}
            aria-label={
              project.octane && project.mode === "native" && isServedByPhp(project)
                ? t("Start Octane for {{name}}", { name: project.name })
                : t("Start {{service}}", { service: project.name })
            }
            onClick={(event) => run(event, start)}
          >
            {t("Start")}
          </Button>
        ) : (
          <Link
            data-target="details"
            to="/projects/$id"
            params={params}
            search={{ space: "development" }}
            className={cn(buttonVariants({ size: "sm", variant: "outline" }), "w-28")}
          >
            {t("Details")}
            <span className="sr-only"> {project.name}</span>
          </Link>
        )}
      </div>
      {error != null && (
        <p role="alert" className="col-span-full mt-1 text-xs text-destructive wrap-anywhere">
          {getErrorMessage(error, t("An error occurred. Please try again."))}
        </p>
      )}
    </li>
  );
}
