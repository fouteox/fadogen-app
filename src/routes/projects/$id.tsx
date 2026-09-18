import { createFileRoute, notFound } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import {
  useProject,
  useUpdateProject,
  useSetSharingPassword,
  useSetProjectOctane,
} from "@/hooks/queries/use-projects";
import { usePhpVersions } from "@/hooks/queries/use-php";
import { projectQueries } from "@/lib/queries/projects";
import { phpQueries } from "@/lib/queries/php";
import { isNotFoundError } from "@/types";
import { useTunnelState, useStartTunnel, useStopTunnel } from "@/hooks/queries/use-tunnels";
import { revealItemInDir, openUrl } from "@tauri-apps/plugin-opener";
import {
  ChevronRight,
  ArrowUpRight,
  Copy,
  Check,
  Globe,
  Loader2,
  RefreshCw,
  Square,
  Terminal,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { Tooltip, TooltipTrigger, TooltipContent } from "@/components/ui/tooltip";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { toast } from "sonner";
import { useState } from "react";
import { cn, getErrorMessage } from "@/lib/utils";
import { useCopyToClipboard } from "@/hooks/use-copy-to-clipboard";
import {
  useModeStatus,
  usePolledModeStatus,
  useProjectContainerState,
  useProjectMode,
} from "@/hooks/queries/use-mode";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";
import { ModeSwitchDialog } from "@/components/mode-switch-dialog";
import { isNativePlanEmpty } from "@/lib/native-plan";
import { dataCopyPhaseLabel } from "@/lib/data-copy";
import { useDataCopyStore } from "@/stores/data-copy";
import type { NativeSwitchPlan } from "@/bindings";
import { containerModeUnavailableReason } from "@/lib/podman";
import { unitRoleLabel } from "@/lib/units";
import { DEV_MODE, type DevMode, type Project, type UnitStatus } from "@/types";
import * as api from "@/lib/api";
import { OnAirIndicator } from "@/components/on-air-indicator";
import { OpenInIdeButton } from "@/components/open-in-ide-button";
import { UnitLogsViewer } from "@/components/unit-logs-viewer";

export const Route = createFileRoute("/projects/$id")({
  loader: async ({ context: { queryClient }, params }) => {
    try {
      await Promise.all([
        queryClient.query({ ...projectQueries.detail(params.id), staleTime: "static" }),
        queryClient.query({ ...phpQueries.versions(), staleTime: "static" }),
      ]);
    } catch (err) {
      // A genuinely missing project should reach the route's not-found UI, not
      // the generic error boundary that wraps real loader failures.
      if (isNotFoundError(err)) throw notFound();
      throw err;
    }
  },
  component: ProjectDetailPage,
  notFoundComponent: ProjectNotFound,
});

/**
 * The project's container switch and the Units it has deposited, shown in
 * Container mode only: its pod, and the members the pod's service drives.
 * Switched on means the deposited pod file carries its [Install] section, so
 * systemd brings the pod back at every Machine boot (ADR 0017); the observed
 * states come from the polled mode status, and every journal is one click
 * away (issue #139).
 */
function ContainerSection({
  projectId,
  mode,
  octane,
}: {
  projectId: string;
  mode: DevMode;
  octane: boolean;
}) {
  const { t } = useTranslation();
  // Polled: no event fires when the pod dies or restarts, only the poll
  // keeps these indicators honest while the page stays open.
  const modeStatus = usePolledModeStatus();
  const { stateQuery, mutation } = useProjectContainerState(projectId);
  const octaneMutation = useSetProjectOctane();
  const [openLogsService, setOpenLogsService] = useState<string | null>(null);

  // The pod belongs to a container project alone (ADR 0025).
  if (mode !== DEV_MODE.CONTAINER) return null;

  // A null state means THIS project never deposited a pod — including a
  // reference copy pinned to a deleted project's identity after a reused
  // hostname: that ghost's still-running services and journals belong to
  // the ghost, never presented as this project's (review of PR #63).
  const recorded = stateQuery.data ?? null;
  // One observation carries every project's Units, each tagged with the
  // identity its deposited pod file records: this project's are the ones
  // carrying its own, pod first and then the members (ADR 0017). Nothing
  // is observed while the Machine is down, and an unobserved Unit has no
  // state and no journal to offer.
  const units =
    recorded === null
      ? []
      : (modeStatus?.units ?? []).filter((unit) => unit.project?.identity === recorded.identity);
  // Each Unit says what it does for the project, so the pod is found and
  // every row named without the page re-deriving a Quadlet naming rule of
  // its own.
  const podUnit = units.find((unit) => unit.project?.role === "pod") ?? null;
  const members = units.flatMap((unit) => {
    const role = unit.project?.role;
    return role === undefined || role === "pod" ? [] : [{ unit, role }];
  });
  // The journal stays open only while its Unit is still observed: a Machine
  // that stops takes the rows away, and a panel left behind would show a
  // read error instead of closing.
  const openUnit = units.find((unit) => unit.name === openLogsService) ?? null;
  // An unreadable reference copy is an error, never "switched off": the
  // control is disabled and the failure shown instead of a false OFF.
  const switchedOn = recorded?.switchedOn ?? false;
  const stateError = stateQuery.isError
    ? getErrorMessage(stateQuery.error, t("The switch state could not be read"))
    : null;
  const toggleLogs = (service: string) =>
    setOpenLogsService((open) => (open === service ? null : service));

  const handleSwitch = (checked: boolean) => {
    mutation.mutate(checked, {
      onSuccess: () =>
        toast.success(checked ? t("Project switched on") : t("Project switched off")),
      onError: (error) => toast.error(getErrorMessage(error, t("Failed to switch the project"))),
    });
  };

  const handleOctane = (checked: boolean) => {
    octaneMutation.mutate(
      { id: projectId, octane: checked },
      {
        onSuccess: () => toast.success(checked ? t("Octane enabled") : t("Octane disabled")),
        onError: (error) => toast.error(getErrorMessage(error, t("Failed to update Octane"))),
      },
    );
  };

  return (
    <div>
      <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
        {t("Container")}
      </h2>
      <div className="divide-y divide-border">
        <div className="flex items-center justify-between py-3.5">
          <div className="flex items-center gap-2 min-w-0">
            <span className="text-sm">{t("Pod")}</span>
            <UnitState unit={podUnit} />
          </div>
          <div className="flex items-center gap-1">
            <UnitLogsButton unit={podUnit} openService={openLogsService} onToggle={toggleLogs} />
            {mutation.isPending && <Loader2 className="size-3 animate-spin" />}
            <Switch
              size="sm"
              checked={switchedOn}
              disabled={mutation.isPending || stateQuery.isPending || stateQuery.isError}
              onCheckedChange={handleSwitch}
            />
          </div>
        </div>
        {/* The members the pod's service drives: PHP, and the database and
            cache the project's `.env` asked for (ADR 0013). */}
        {members.map(({ unit, role }) => (
          <div key={unit.name} className="flex items-center justify-between py-3.5">
            <div className="flex items-center gap-2 min-w-0">
              <span className="truncate text-sm">{unitRoleLabel(t, role)}</span>
              <UnitState unit={unit} />
            </div>
            <UnitLogsButton unit={unit} openService={openLogsService} onToggle={toggleLogs} />
          </div>
        ))}
        <div className="flex items-center justify-between py-3.5">
          <div className="min-w-0">
            <span className="text-sm">{t("Laravel Octane")}</span>
            <p className="text-xs text-muted-foreground">
              {t("Runs the pod on octane:start; saves reload the workers")}
            </p>
          </div>
          <div className="flex items-center gap-1">
            {octaneMutation.isPending && <Loader2 className="size-3 animate-spin" />}
            <Switch
              size="sm"
              checked={octane}
              disabled={octaneMutation.isPending}
              onCheckedChange={handleOctane}
            />
          </div>
        </div>
        {stateError && (
          <div className="py-3.5">
            <p className="text-xs text-destructive">{stateError}</p>
          </div>
        )}
        {openUnit !== null && (
          <div className="py-3.5">
            <UnitLogsViewer service={openUnit.name} />
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * Observed state of one of a project's Units, or nothing while the Machine
 * observes none. A Unit meant to run and found inactive has failed; one the
 * developer switched off is expected inactive, and a deliberate off must
 * never be painted as a failure (review of PR #63).
 */
function UnitState({ unit }: { unit: UnitStatus | null }) {
  const { t } = useTranslation();
  if (unit === null) return null;

  return (
    <span className="flex items-center gap-1.5 text-xs text-muted-foreground">
      <span
        className={cn(
          "size-2 rounded-full",
          unit.active
            ? "bg-success animate-pulse-indicator"
            : unit.desiredActive
              ? "bg-destructive"
              : "bg-muted-foreground/50",
        )}
      />
      {unit.active ? t("Active") : t("Inactive")}
    </span>
  );
}

/** Opens the journal of one observed Unit, one panel at a time. */
function UnitLogsButton({
  unit,
  openService,
  onToggle,
}: {
  unit: UnitStatus | null;
  openService: string | null;
  onToggle: (service: string) => void;
}) {
  const { t } = useTranslation();

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant="ghost"
            size="icon-xs"
            className={cn(unit !== null && openService === unit.name && "bg-accent")}
            disabled={unit === null}
            onClick={() => unit !== null && onToggle(unit.name)}
          >
            <Terminal className="size-3" />
          </Button>
        }
      />
      <TooltipContent>{t("Logs")}</TooltipContent>
    </Tooltip>
  );
}

/**
 * The project's own mode (ADR 0025): Native renders it to the PHP-FPM of
 * its version, Container to its pod's published port, and both run side by
 * side with the other projects. Moving into the Container mode switches the
 * pod on; the switch below turns it off again without leaving the mode.
 */
function ModeSection({ project }: { project: Project }) {
  const { t } = useTranslation();
  const status = useModeStatus();
  const modeMutation = useProjectMode(project.id);
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();
  // The pending gesture: which mode it moves to, and the plan the developer
  // decides on. Going Native the plan IS the gesture, going Container it
  // announces what coming back will take (ADR 0025).
  const [pending, setPending] = useState<{ target: DevMode; plan: NativeSwitchPlan } | null>(null);
  const [computing, setComputing] = useState(false);

  const unavailable = status ? containerModeUnavailableReason(t, status.podman) : null;
  // What the project's data is doing right now, if it is travelling: a
  // logical dump has no size to report, so the backend names its phase
  // (ADR 0025).
  const copyPhase = useDataCopyStore((state) => state.phases[project.id]);
  // The data notice is owed once per project, unless the developer silenced
  // it for every project (ADR 0025).
  const showsDataNotice =
    !project.mode_notice_acknowledged && settings?.modeDataNoticeAcknowledged !== true;
  const isBusy = modeMutation.isPending || updateSettings.isPending || computing;

  const switchTo = (mode: DevMode, planAccepted = false) => {
    modeMutation.mutate(
      { mode, planAccepted },
      {
        onSuccess: () =>
          toast.success(
            mode === DEV_MODE.CONTAINER
              ? t("Project switched to Container mode")
              : t("Project switched to Native mode"),
          ),
        onError: (error) => toast.error(getErrorMessage(error, t("Failed to switch the mode"))),
      },
    );
  };

  const handleChange = async (value: string | null) => {
    if (value === null || isBusy || value === project.mode) return;
    const target = value as DevMode;
    setComputing(true);
    try {
      if (target === DEV_MODE.NATIVE) {
        // The way back needs the plan. It is read over the network, and a
        // read that fails refuses the gesture: switching blind would leave
        // the project addressing services this machine does not run.
        const plan = await api.planNativeSwitch(project.id);
        if (isNativePlanEmpty(plan)) switchTo(target);
        else setPending({ target, plan });
        return;
      }
      // The way in only announces the plan; the switch itself does not
      // depend on it, so a failed read costs the announcement alone.
      const plan = await api.planNativeSwitch(project.id).catch(() => null);
      if (plan !== null && (showsDataNotice || !isNativePlanEmpty(plan))) {
        setPending({ target, plan });
        return;
      }
      if (plan === null && showsDataNotice) {
        setPending({ target, plan: { installs: [], envWrites: [], warnings: [] } });
        return;
      }
      switchTo(target);
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to switch the mode")));
    } finally {
      setComputing(false);
    }
  };

  const confirmPending = async (silenced: boolean) => {
    if (pending === null) return;
    const { target } = pending;
    setPending(null);
    if (target === DEV_MODE.NATIVE) {
      switchTo(target, true);
      return;
    }
    // The acknowledgement lands BEFORE the switch: a failure here would
    // otherwise reopen the notice at every later gesture, or skip it for
    // good on a silenced box that never reached the settings.
    try {
      await api.acknowledgeProjectModeNotice(project.id);
      if (silenced) {
        await updateSettings.mutateAsync({ modeDataNoticeAcknowledged: true });
      }
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to switch the mode")));
      return;
    }
    switchTo(target);
  };

  return (
    <div>
      <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
        {t("Mode")}
      </h2>
      <div className="divide-y divide-border">
        <div className="flex items-center justify-between py-3.5">
          <div className="min-w-0">
            <span className="text-sm">{t("Local mode")}</span>
            <p className="text-xs text-muted-foreground">
              {project.mode === DEV_MODE.CONTAINER
                ? t("Served from this project's pod")
                : t("Served from the PHP-FPM of its version")}
            </p>
          </div>
          <div className="flex items-center gap-1">
            {isBusy && <Loader2 className="size-3 animate-spin" />}
            <Select value={project.mode} onValueChange={(value) => void handleChange(value)}>
              <SelectTrigger size="sm" className="w-32" disabled={isBusy}>
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value={DEV_MODE.NATIVE}>{t("Native")}</SelectItem>
                <SelectItem value={DEV_MODE.CONTAINER} disabled={unavailable !== null}>
                  {t("Container")}
                </SelectItem>
              </SelectContent>
            </Select>
          </div>
        </div>
        {copyPhase !== undefined && (
          <div className="py-3.5">
            <p className="text-xs text-muted-foreground">{dataCopyPhaseLabel(t, copyPhase)}</p>
          </div>
        )}
        {unavailable !== null && project.mode === DEV_MODE.NATIVE && (
          <div className="py-3.5">
            <p className="text-xs text-muted-foreground">{unavailable}</p>
          </div>
        )}
      </div>

      <ModeSwitchDialog
        open={pending !== null}
        target={pending?.target ?? DEV_MODE.NATIVE}
        plan={pending?.plan ?? null}
        showDataNotice={showsDataNotice}
        busy={modeMutation.isPending}
        onConfirm={(silenced) => void confirmPending(silenced)}
        onCancel={() => setPending(null)}
      />
    </div>
  );
}

function ProjectNotFound() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Project Not Found")} showBack />
      <div className="flex flex-1 items-center justify-center px-4">
        <p className="text-sm text-muted-foreground">
          {t('The project with ID "{{id}}" was not found.', { id })}
        </p>
      </div>
    </div>
  );
}

function ProjectDetailPage() {
  const { t } = useTranslation();
  const { id } = Route.useParams();
  const { data: project } = useProject(id);
  const updateProjectMutation = useUpdateProject();

  const { data: phpVersions = [] } = usePhpVersions();

  const tunnelState = useTunnelState(id);
  const startTunnelMutation = useStartTunnel();
  const stopTunnelMutation = useStopTunnel();

  const { hasCopied: hasCopiedUrl, copy: copyUrl } = useCopyToClipboard();
  const { hasCopied: hasCopiedPassword, copy: copyPassword } = useCopyToClipboard();
  const sharingPasswordMutation = useSetSharingPassword();

  // The loader guarantees the project is cached before this renders (a missing
  // project is routed to `notFoundComponent`). This narrows the type for the
  // rare case where the cache entry was evicted mid-render.
  if (!project) return null;

  const handleOpenPath = async () => {
    try {
      await revealItemInDir(project.path);
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to open folder")));
    }
  };

  const handleOpenUrl = async () => {
    try {
      await openUrl(project.local_url);
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to open URL")));
    }
  };

  const handlePhpVersionChange = async (value: string | null) => {
    if (!value) return;
    try {
      await updateProjectMutation.mutateAsync({ id: project.id, phpVersion: value });
      toast.success(t("PHP version updated"));
    } catch (error) {
      toast.error(getErrorMessage(error, t("Failed to update PHP version")));
    }
  };

  const installedPhpVersions = phpVersions.filter((v) => v.is_installed);
  const defaultPhpVersion = phpVersions.find((v) => v.is_default)?.version ?? null;

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={project.name} showBack />
      <div className="flex-1 overflow-y-auto px-6 py-6">
        <div className="space-y-8">
          {/* General */}
          <div className="space-y-1">
            <button
              onClick={handleOpenPath}
              className="group -mx-2 flex w-full items-center gap-3 rounded-md px-2 py-3.5 text-left transition-all hover:bg-muted/50"
            >
              <div className="flex-1 min-w-0">
                <p className="text-xs text-muted-foreground">{t("Path")}</p>
                <p className="mt-0.5 truncate text-sm">{project.path}</p>
              </div>
              <ChevronRight className="size-4 shrink-0 text-muted-foreground opacity-0 transition-all group-hover:opacity-100" />
            </button>

            <button
              onClick={handleOpenUrl}
              className="group -mx-2 flex w-full items-center gap-3 rounded-md px-2 py-3.5 text-left transition-all hover:bg-muted/50"
            >
              <div className="flex-1 min-w-0">
                <p className="text-xs text-muted-foreground">{t("Local URL")}</p>
                <p className="mt-0.5 truncate text-sm">{project.local_url}</p>
              </div>
              <ArrowUpRight className="size-4 shrink-0 text-muted-foreground opacity-0 transition-all group-hover:opacity-100" />
            </button>

            <div className="-mx-2 flex items-center justify-between px-2 py-3.5">
              <p className="text-xs text-muted-foreground">{t("Editor")}</p>
              <OpenInIdeButton projectPath={project.path} />
            </div>
          </div>

          {/* Versions */}
          <div>
            <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("Versions")}
            </h2>
            <div className="divide-y divide-border">
              <div className="flex items-center justify-between py-3.5">
                <div className="flex items-center gap-2">
                  <span className="text-sm">PHP</span>
                  {project.php_version === "default" && defaultPhpVersion && (
                    <Badge variant="secondary">{defaultPhpVersion}</Badge>
                  )}
                </div>
                <Select value={project.php_version} onValueChange={handlePhpVersionChange}>
                  <SelectTrigger size="sm" className="w-28">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="default">{t("Default")}</SelectItem>
                    {installedPhpVersions.map((v) => (
                      <SelectItem key={v.version} value={v.version}>
                        {v.version}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            </div>
          </div>

          {/* The project's own mode (ADR 0025) */}
          <ModeSection project={project} />

          {/* Container mode: the per-project switch (ADR 0017) */}
          <ContainerSection projectId={project.id} mode={project.mode} octane={project.octane} />

          {/* Sharing */}
          <div>
            <h2 className="mb-1 text-xs font-medium uppercase tracking-wide text-muted-foreground">
              {t("Sharing")}
            </h2>
            <div className="divide-y divide-border">
              {/* Public URL */}
              <div className="flex items-center justify-between py-3.5">
                <div className="flex items-center gap-2 min-w-0">
                  {tunnelState.status === "running" && <OnAirIndicator />}
                  <span className="text-sm">
                    {tunnelState.status === "running" ? (
                      <button
                        onClick={() => openUrl(tunnelState.url)}
                        className="font-mono text-xs text-primary hover:underline truncate max-w-50 inline-block align-bottom"
                        title={tunnelState.url}
                      >
                        {tunnelState.url.replace("https://", "")}
                      </button>
                    ) : (
                      t("Public URL")
                    )}
                  </span>
                </div>
                <div className="flex items-center gap-1">
                  {tunnelState.status === "running" && (
                    <>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              onClick={() => copyUrl(tunnelState.url)}
                            >
                              {hasCopiedUrl ? (
                                <Check className="size-3" />
                              ) : (
                                <Copy className="size-3" />
                              )}
                            </Button>
                          }
                        />
                        <TooltipContent>
                          {hasCopiedUrl ? t("Copied!") : t("Copy URL")}
                        </TooltipContent>
                      </Tooltip>
                      <Button
                        variant="ghost"
                        size="xs"
                        onClick={() => stopTunnelMutation.mutate(id)}
                      >
                        <Square className="size-3" />
                        {t("Stop")}
                      </Button>
                    </>
                  )}
                  {tunnelState.status === "stopping" && (
                    <Button variant="ghost" size="xs" disabled>
                      <Loader2 className="size-3 animate-spin" />
                      {t("Stop")}
                    </Button>
                  )}
                  {(tunnelState.status === "idle" || tunnelState.status === "failed") && (
                    <Button
                      variant="ghost"
                      size="xs"
                      onClick={() => startTunnelMutation.mutate(id)}
                    >
                      <Globe className="size-3" />
                      {t("Share")}
                    </Button>
                  )}
                  {tunnelState.status === "starting" && (
                    <Button variant="ghost" size="xs" disabled>
                      <Loader2 className="size-3 animate-spin" />
                      {t("Share")}
                    </Button>
                  )}
                </div>
              </div>

              {/* Password */}
              <div className="flex items-center justify-between py-3.5">
                <div className="flex items-center gap-2 min-w-0">
                  <span className="text-sm">{t("Password")}</span>
                  {project.sharing_password && (
                    <span className="font-mono text-xs text-muted-foreground">
                      user / {project.sharing_password}
                    </span>
                  )}
                </div>
                <div className="flex items-center gap-1">
                  {project.sharing_password && (
                    <>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              onClick={() => copyPassword(project.sharing_password!)}
                            >
                              {hasCopiedPassword ? (
                                <Check className="size-3" />
                              ) : (
                                <Copy className="size-3" />
                              )}
                            </Button>
                          }
                        />
                        <TooltipContent>
                          {hasCopiedPassword ? t("Copied!") : t("Copy password")}
                        </TooltipContent>
                      </Tooltip>
                      <Tooltip>
                        <TooltipTrigger
                          render={
                            <Button
                              variant="ghost"
                              size="icon-xs"
                              disabled={sharingPasswordMutation.isPending}
                              onClick={() =>
                                sharingPasswordMutation.mutate(
                                  { projectId: id, enabled: true },
                                  {
                                    onError: (error) =>
                                      toast.error(
                                        getErrorMessage(error, t("Failed to regenerate password")),
                                      ),
                                  },
                                )
                              }
                            >
                              {sharingPasswordMutation.isPending ? (
                                <Loader2 className="size-3 animate-spin" />
                              ) : (
                                <RefreshCw className="size-3" />
                              )}
                            </Button>
                          }
                        />
                        <TooltipContent>{t("Regenerate")}</TooltipContent>
                      </Tooltip>
                    </>
                  )}
                  <Switch
                    size="sm"
                    checked={project.sharing_password !== null}
                    disabled={sharingPasswordMutation.isPending}
                    onCheckedChange={(checked) =>
                      sharingPasswordMutation.mutate(
                        { projectId: id, enabled: checked },
                        {
                          onError: (error) =>
                            toast.error(getErrorMessage(error, t("Failed to update password"))),
                        },
                      )
                    }
                  />
                </div>
              </div>

              {/* Error */}
              {tunnelState.status === "failed" && (
                <div className="py-3.5">
                  <p className="text-xs text-destructive">{tunnelState.error}</p>
                </div>
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
