import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Play, Square, Loader2, RefreshCw, Terminal } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { LogsViewer } from "@/components/logs-viewer";
import { UnitLogsViewer, unitDisplayName } from "@/components/unit-logs-viewer";
import { modeQueries } from "@/lib/queries/mode";
import { caddyQueries } from "@/lib/queries/caddy";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Button } from "@/components/ui/button";
import { useContainerStack, useImagePullProgress, useMachinePhase } from "@/hooks/queries/use-mode";
import { useCaddy } from "@/hooks/queries/use-caddy";
import {
  containerModeNextStep,
  containerModeUnavailableReason,
  isTransientMachineState,
  machineStateLabel,
} from "@/lib/podman";
import { cn } from "@/lib/utils";
import { CADDY_STATUS, type MachineState, type PodmanStatus, type UnitStatus } from "@/types";

export const Route = createFileRoute("/")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.query({ ...modeQueries.status(), staleTime: "static" }),
      queryClient.query({ ...caddyQueries.status(), staleTime: "static" }),
    ]),
  component: DashboardPage,
});

function DashboardPage() {
  const { t } = useTranslation();
  const { status, error, reconcile, isReconciling } = useContainerStack();
  // A creation or a start in progress (event-driven) wins over the polled
  // Machine state, which can lag behind for minutes during an init.
  const machinePhase = useMachinePhase();
  const machineState = machinePhase ?? status?.machine ?? null;
  // Pinned images being pre-pulled by a switch or the startup
  // reconciliation (ADR 0015): an image can weigh hundreds of megabytes,
  // the wait must be named.
  const imagePull = useImagePullProgress();
  const {
    status: caddyStatus,
    isOperating: caddyOperating,
    error: caddyError,
    logs,
    showLogs,
    start: startCaddy,
    stop: stopCaddy,
    clearLogs,
    toggleLogs,
  } = useCaddy();

  const handleToggleCaddy = () => {
    if (caddyStatus === CADDY_STATUS.RUNNING) {
      stopCaddy();
    } else {
      startCaddy();
    }
  };

  const isCaddyBusy = caddyOperating;

  // The Proxy local (Caddy) is common to both modes, so its controls stay
  // available whichever mode is active.
  const toolbarActions = (
    <div className="flex items-center gap-1">
      <GlassIconButton
        onClick={toggleLogs}
        title={t("Logs")}
        className={cn(showLogs && "bg-accent")}
      >
        <Terminal className="size-4" />
      </GlassIconButton>
      <GlassIconButton
        onClick={handleToggleCaddy}
        title={
          caddyStatus === CADDY_STATUS.RUNNING
            ? t("Stop {{service}}", { service: "Caddy" })
            : t("Start {{service}}", { service: "Caddy" })
        }
        className={isCaddyBusy ? "pointer-events-none opacity-50" : ""}
      >
        {isCaddyBusy ? (
          <Loader2 className="size-5 animate-spin" />
        ) : caddyStatus === CADDY_STATUS.RUNNING ? (
          <Square className="size-4" />
        ) : (
          <Play className="size-4 ml-0.5" />
        )}
      </GlassIconButton>
    </div>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Dashboard")} actions={toolbarActions} />
      <div className="flex flex-1 flex-col min-h-0 p-4 space-y-6 overflow-y-auto">
        <ErrorBanner error={error || caddyError} />

        {imagePull && (
          <div className="flex items-center gap-2 text-sm text-muted-foreground">
            <Loader2 className="size-4 shrink-0 animate-spin" />
            <span className="truncate">
              {t("Pulling image {{reference}} ({{index}}/{{total}})…", {
                reference: imagePull.reference,
                index: imagePull.index,
                total: imagePull.total,
              })}
            </span>
          </div>
        )}

        {/* Status Cards: the Proxy local and the Engine, in both modes */}
        <div className="space-y-3">
          <h2 className="text-sm font-medium text-muted-foreground">{t("Services Status")}</h2>
          <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
            <StatusCard
              title="Caddy"
              status={caddyStatus === CADDY_STATUS.RUNNING ? "running" : "stopped"}
              hasError={!!caddyError}
            />
            {status && (
              <PodmanStatusCard
                podman={status.podman}
                machine={machineState}
                hasContainerProjects={status.hasContainerProjects}
              />
            )}
          </div>
        </div>

        {/* Fadogen's Units, as soon as one project runs in a pod */}
        {status?.hasContainerProjects && (
          <UnitsSection
            units={status.units}
            onReconcile={reconcile}
            isReconciling={isReconciling}
          />
        )}

        {/* Caddy Logs Panel */}
        {showLogs && <LogsViewer title={t("Caddy Logs")} logs={logs} onClear={clearLogs} />}
      </div>
    </div>
  );
}

/**
 * Fadogen's own Units as systemd sees them in the Machine — the static
 * catalog, which belongs to no project — with their journal on demand (this
 * is where the Traefik logs used to live). A project's pod and members are
 * shown on that project's page, where the developer decides about them
 * (issue #139).
 */
function UnitsSection({
  units,
  onReconcile,
  isReconciling,
}: {
  units: UnitStatus[] | null;
  onReconcile: () => void;
  isReconciling: boolean;
}) {
  const { t } = useTranslation();
  const [openLogsService, setOpenLogsService] = useState<string | null>(null);
  // One observation carries every project's Units too, each tagged with the
  // identity its deposited pod file records (ADR 0017): the ones carrying
  // none are Fadogen's own.
  const catalog = (units ?? []).filter((unit) => unit.project === null);

  return (
    <div className="space-y-3">
      <div className="flex items-center justify-between gap-2">
        <h2 className="text-sm font-medium text-muted-foreground">{t("Units")}</h2>
        {/* Replays the launch reconciliation and consumes the durable
            Machine tokens on success: the retry the banner asks for
            (ADR 0025). */}
        <Button variant="outline" size="sm" onClick={onReconcile} disabled={isReconciling}>
          {isReconciling ? (
            <Loader2 className="size-3.5 animate-spin" />
          ) : (
            <RefreshCw className="size-3.5" />
          )}
          {t("Reconcile the containers")}
        </Button>
      </div>
      <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
        {catalog.map((unit) => (
          <div
            key={unit.name}
            className="flex items-center gap-3 rounded-lg border border-border p-3"
          >
            {/* Nothing switches the catalog off, so an inactive Unit here
                is a failure — the rule still reads the desired state, the
                one thing that tells the two apart. */}
            <StatusIndicator
              status={unit.active ? "running" : "stopped"}
              hasError={!unit.active && unit.desiredActive}
            />
            <div className="flex-1 min-w-0">
              <div className="font-medium text-sm">{unitDisplayName(unit.name)}</div>
              <div className="text-xs text-muted-foreground">
                {unit.active ? t("Active") : t("Inactive")}
              </div>
            </div>
            <GlassIconButton
              onClick={() => setOpenLogsService(openLogsService === unit.name ? null : unit.name)}
              title={t("Logs")}
              className={cn("size-7", openLogsService === unit.name && "bg-accent")}
            >
              <Terminal className="size-4" />
            </GlassIconButton>
          </div>
        ))}
      </div>
      {openLogsService && <UnitLogsViewer service={openLogsService} />}
    </div>
  );
}

interface StatusCardProps {
  title: string;
  status: "running" | "stopped" | "error";
  hasError?: boolean;
}

function StatusCard({ title, status, hasError }: StatusCardProps) {
  const { t } = useTranslation();

  return (
    <div className="flex items-center gap-3 rounded-lg border border-border p-3">
      <StatusIndicator status={status} hasError={hasError} />
      <div className="flex-1">
        <div className="font-medium text-sm">{title}</div>
        <div className="text-xs text-muted-foreground">
          {hasError ? t("Error") : status === "running" ? t("Running") : t("Stopped")}
        </div>
      </div>
    </div>
  );
}

/**
 * Engine card: whether Podman makes the Container mode available, and when it
 * does not, why and what the developer can do about it. Fadogen never installs
 * Podman nor elevates privileges on their behalf.
 */
function PodmanStatusCard({
  podman,
  machine,
  hasContainerProjects,
}: {
  podman: PodmanStatus;
  machine: MachineState | null;
  hasContainerProjects: boolean;
}) {
  const { t } = useTranslation();
  const reason = containerModeUnavailableReason(t, podman);
  const nextStep = containerModeNextStep(t, podman);
  const detail = podman.installed
    ? t("Version {{version}}", { version: podman.version ?? "" })
    : t("Not installed");
  const machineLabel = machineStateLabel(t, machine);
  const machineInTransition = machine !== null && isTransientMachineState(machine);
  // At startup an absent Machine is deliberately not created (creation only
  // happens when a project enters the Container mode): surface it as soon as
  // a project needs it.
  const machineMissingInContainerMode = hasContainerProjects && machine === "absent";

  return (
    <div className="flex items-start gap-3 rounded-lg border border-border p-3">
      <StatusIndicator
        status={reason === null ? "running" : "stopped"}
        hasError={reason !== null}
      />
      <div className="flex-1 min-w-0">
        <div className="font-medium text-sm">Podman</div>
        <div className="text-xs text-muted-foreground">{detail}</div>
        {machineLabel !== null && (
          <div className="mt-1 flex items-center gap-1.5 text-xs text-muted-foreground">
            {machineInTransition && <Loader2 className="size-3 animate-spin" />}
            <span>{machineLabel}</span>
          </div>
        )}
        {machineMissingInContainerMode && (
          <div className="mt-1 text-xs text-destructive">
            {t(
              "The default Podman Machine does not exist; switch a project back to Container mode to create it",
            )}
          </div>
        )}
        {reason !== null && (
          <div className="mt-1 text-xs text-destructive">
            <div>{reason}</div>
            {nextStep && <div className="text-muted-foreground">{nextStep}</div>}
          </div>
        )}
      </div>
    </div>
  );
}

function StatusIndicator({ status, hasError }: { status: string; hasError?: boolean }) {
  return (
    <span
      className={cn(
        "size-2.5 rounded-full",
        hasError
          ? "bg-destructive"
          : status === "running"
            ? "bg-success animate-pulse-indicator"
            : "bg-muted-foreground/50",
      )}
    />
  );
}
