import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Play, Square, Loader2, Terminal } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { LogsViewer } from "@/components/logs-viewer";
import { StatusIndicator } from "@/components/status-indicator";
import { PodmanStatusCard } from "@/components/podman-status-card";
import { UnitsSection } from "@/components/units-section";
import { modeQueries } from "@/lib/queries/mode";
import { caddyQueries } from "@/lib/queries/caddy";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { useContainerStack, useImagePullProgress } from "@/hooks/queries/use-mode";
import { useCaddy } from "@/hooks/queries/use-caddy";
import { cn } from "@/lib/utils";
import { CADDY_STATUS } from "@/types";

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
              running={caddyStatus === CADDY_STATUS.RUNNING}
              hasError={!!caddyError}
            />
            <PodmanStatusCard />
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

interface StatusCardProps {
  title: string;
  running: boolean;
  hasError?: boolean;
}

function StatusCard({ title, running, hasError }: StatusCardProps) {
  const { t } = useTranslation();

  return (
    <div className="flex items-center gap-3 rounded-lg border border-border p-3">
      <StatusIndicator tone={hasError ? "failed" : running ? "active" : "inactive"} />
      <div className="flex-1">
        <div className="font-medium text-sm">{title}</div>
        <div className="text-xs text-muted-foreground">
          {hasError ? t("Error") : running ? t("Running") : t("Stopped")}
        </div>
      </div>
    </div>
  );
}
