import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Play, Square, Loader2, Terminal } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { LogsViewer } from "@/components/logs-viewer";
import { modeQueries } from "@/lib/queries/mode";
import { caddyQueries } from "@/lib/queries/caddy";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ModeOrbitalToggle } from "@/components/mode-orbital-toggle";
import { useMode } from "@/hooks/queries/use-mode";
import { useCaddy } from "@/hooks/queries/use-caddy";
import { containerModeNextStep, containerModeUnavailableReason } from "@/lib/podman";
import { cn } from "@/lib/utils";
import { DEV_MODE, CADDY_STATUS, type PodmanStatus } from "@/types";

export const Route = createFileRoute("/")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(modeQueries.status()),
      queryClient.ensureQueryData(caddyQueries.status()),
    ]),
  component: DashboardPage,
});

function DashboardPage() {
  const { t } = useTranslation();
  const {
    status,
    isSwitching,
    error,
    switchMode,
    traefikLogs,
    showTraefikLogs,
    clearTraefikLogs,
    toggleTraefikLogs,
  } = useMode();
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

  const isNativeMode = status?.currentMode === DEV_MODE.NATIVE;
  const isDockerMode = status?.currentMode === DEV_MODE.DOCKER;
  const isCaddyBusy = caddyOperating;
  const containerModeUnavailableMessage = status
    ? containerModeUnavailableReason(t, status.podman)
    : t("Checking Podman…");

  const toolbarActions = (
    <div className="flex items-center gap-1">
      {isNativeMode && (
        <>
          <GlassIconButton
            onClick={toggleLogs}
            title={t("Logs")}
            className={cn(showLogs && "bg-accent", isSwitching && "pointer-events-none opacity-50")}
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
            className={isCaddyBusy || isSwitching ? "pointer-events-none opacity-50" : ""}
          >
            {isCaddyBusy ? (
              <Loader2 className="size-5 animate-spin" />
            ) : caddyStatus === CADDY_STATUS.RUNNING ? (
              <Square className="size-4" />
            ) : (
              <Play className="size-4 ml-0.5" />
            )}
          </GlassIconButton>
        </>
      )}
      {isDockerMode && status?.traefikRunning && (
        <GlassIconButton
          onClick={toggleTraefikLogs}
          title={t("Logs")}
          className={cn(
            showTraefikLogs && "bg-accent",
            isSwitching && "pointer-events-none opacity-50",
          )}
        >
          <Terminal className="size-4" />
        </GlassIconButton>
      )}
    </div>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Dashboard")}
        center={
          <ModeOrbitalToggle
            currentMode={isNativeMode ? "native" : "docker"}
            onSwitch={(mode) => switchMode(mode === "native" ? DEV_MODE.NATIVE : DEV_MODE.DOCKER)}
            isDisabled={isSwitching}
            isDockerUnavailable={containerModeUnavailableMessage !== null}
            dockerUnavailableReason={containerModeUnavailableMessage ?? undefined}
          />
        }
        actions={toolbarActions}
      />
      <div className="flex flex-1 flex-col min-h-0 p-4 space-y-6 overflow-y-auto">
        <ErrorBanner error={error || caddyError} />

        {/* Status Cards */}
        {isNativeMode && (
          <div className="space-y-3">
            <h2 className="text-sm font-medium text-muted-foreground">{t("Services Status")}</h2>
            <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
              <StatusCard
                title="Caddy"
                status={caddyStatus === CADDY_STATUS.RUNNING ? "running" : "stopped"}
                hasError={!!caddyError}
              />
              {status && <PodmanStatusCard podman={status.podman} />}
            </div>
          </div>
        )}

        {isDockerMode && (
          <div className="space-y-3">
            <h2 className="text-sm font-medium text-muted-foreground">{t("Docker Status")}</h2>
            <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
              {status && <PodmanStatusCard podman={status.podman} />}
              <StatusCard title="Traefik" status={status?.traefikRunning ? "running" : "stopped"} />
            </div>
          </div>
        )}

        {/* Caddy Logs Panel (Native mode only) */}
        {isNativeMode && showLogs && (
          <LogsViewer title={t("Caddy Logs")} logs={logs} onClear={clearLogs} />
        )}

        {/* Traefik Logs Panel (Docker mode only) */}
        {isDockerMode && showTraefikLogs && (
          <LogsViewer title={t("Traefik Logs")} logs={traefikLogs} onClear={clearTraefikLogs} />
        )}
      </div>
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
 * does not, why and what the developer can do about it. Spin never installs
 * Podman nor elevates privileges on their behalf.
 */
function PodmanStatusCard({ podman }: { podman: PodmanStatus }) {
  const { t } = useTranslation();
  const reason = containerModeUnavailableReason(t, podman);
  const nextStep = containerModeNextStep(t, podman);
  const detail = podman.installed
    ? t("Version {{version}}", { version: podman.version ?? "" })
    : t("Not installed");

  return (
    <div className="flex items-start gap-3 rounded-lg border border-border p-3">
      <StatusIndicator
        status={reason === null ? "running" : "stopped"}
        hasError={reason !== null}
      />
      <div className="flex-1 min-w-0">
        <div className="font-medium text-sm">Podman</div>
        <div className="text-xs text-muted-foreground">{detail}</div>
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
