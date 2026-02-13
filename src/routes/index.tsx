import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useEffect, useRef } from "react";
import {
  Play,
  Square,
  Loader2,
  AlertTriangle,
  Terminal,
  Trash2,
} from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ModeOrbitalToggle } from "@/components/ModeOrbitalToggle";
import { useModeStore } from "@/stores/mode";
import { useCaddyStore } from "@/stores/caddy";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { cn } from "@/lib/utils";
import { DEV_MODE, CADDY_STATUS } from "@/types";

export const Route = createFileRoute("/")({
  component: DashboardPage,
});

function DashboardPage() {
  const { t } = useTranslation();
  const {
    status,
    isLoading,
    isSwitching,
    error,
    initialize,
    refresh,
    switchMode,
    traefikLogs,
    showTraefikLogs,
    addTraefikLog,
    clearTraefikLogs,
    toggleTraefikLogs,
  } = useModeStore();
  const {
    status: caddyStatus,
    isLoading: caddyLoading,
    error: caddyError,
    logs,
    showLogs,
    initialize: initializeCaddy,
    start: startCaddy,
    stop: stopCaddy,
    addLog,
    clearLogs,
    toggleLogs,
  } = useCaddyStore();

  const caddyLogsEndRef = useRef<HTMLDivElement>(null);
  const traefikLogsEndRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    initialize();
    initializeCaddy();
  }, [initialize, initializeCaddy]);

  // Poll Docker status periodically
  useEffect(() => {
    const interval = setInterval(refresh, 5000);
    return () => clearInterval(interval);
  }, [refresh]);

  // Listen for log events
  useTauriEvent("caddy:log", addLog);
  useTauriEvent("traefik:log", addTraefikLog);

  // Auto-scroll to bottom when new Caddy logs arrive
  useEffect(() => {
    if (showLogs && caddyLogsEndRef.current) {
      caddyLogsEndRef.current.scrollIntoView({ behavior: "smooth" });
    }
  }, [logs, showLogs]);

  // Auto-scroll to bottom when new Traefik logs arrive
  useEffect(() => {
    if (showTraefikLogs && traefikLogsEndRef.current) {
      traefikLogsEndRef.current.scrollIntoView({ behavior: "smooth" });
    }
  }, [traefikLogs, showTraefikLogs]);

  const handleToggleCaddy = () => {
    if (caddyStatus === CADDY_STATUS.RUNNING) {
      stopCaddy();
    } else {
      startCaddy();
    }
  };

  const isNativeMode = status?.currentMode === DEV_MODE.NATIVE;
  const isDockerMode = status?.currentMode === DEV_MODE.DOCKER;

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
            className={(caddyLoading || isSwitching) ? "pointer-events-none opacity-50" : ""}
          >
            {caddyLoading ? (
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
          className={cn(showTraefikLogs && "bg-accent", isSwitching && "pointer-events-none opacity-50")}
        >
          <Terminal className="size-4" />
        </GlassIconButton>
      )}
    </div>
  );

  if (isLoading) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Dashboard")} />
        <div className="flex flex-1 items-center justify-center">
          <Loader2 className="size-8 animate-spin text-muted-foreground" />
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Dashboard")}
        center={
          <ModeOrbitalToggle
            currentMode={isNativeMode ? "native" : "docker"}
            onSwitch={(mode) =>
              switchMode(mode === "native" ? DEV_MODE.NATIVE : DEV_MODE.DOCKER)
            }
            isDisabled={isSwitching}
            isDockerUnavailable={!status?.dockerRunning}
            dockerUnavailableReason={
              !status?.dockerAvailable
                ? t("Docker is not installed")
                : !status?.dockerRunning
                  ? t("Docker daemon is not running")
                  : undefined
            }
          />
        }
        actions={toolbarActions}
      />
      <div className="flex flex-1 flex-col min-h-0 p-4 space-y-6 overflow-y-auto">
        {/* Error Display */}
        {(error || caddyError) && (
          <div className="flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{error || caddyError}</span>
          </div>
        )}

        {/* Status Cards */}
        {isNativeMode && (
          <div className="space-y-3">
            <h2 className="text-sm font-medium text-muted-foreground">
              {t("Services Status")}
            </h2>
            <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
              <StatusCard
                title="Caddy"
                status={caddyStatus === CADDY_STATUS.RUNNING ? "running" : "stopped"}
                hasError={!!caddyError}
              />
            </div>
          </div>
        )}

        {isDockerMode && (
          <div className="space-y-3">
            <h2 className="text-sm font-medium text-muted-foreground">
              {t("Docker Status")}
            </h2>
            <div className="grid gap-3 grid-cols-1 sm:grid-cols-2 lg:grid-cols-3">
              <StatusCard
                title="Traefik"
                status={status?.traefikRunning ? "running" : "stopped"}
              />
            </div>
          </div>
        )}

        {/* Caddy Logs Panel (Native mode only) */}
        {isNativeMode && showLogs && (
          <LogsPanel
            title={t("Caddy Logs")}
            logs={logs}
            onClear={clearLogs}
            scrollRef={caddyLogsEndRef}
          />
        )}

        {/* Traefik Logs Panel (Docker mode only) */}
        {isDockerMode && showTraefikLogs && (
          <LogsPanel
            title={t("Traefik Logs")}
            logs={traefikLogs}
            onClear={clearTraefikLogs}
            scrollRef={traefikLogsEndRef}
          />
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
          {hasError
            ? t("Error")
            : status === "running"
              ? t("Running")
              : t("Stopped")}
        </div>
      </div>
    </div>
  );
}

function StatusIndicator({
  status,
  hasError,
}: {
  status: string;
  hasError?: boolean;
}) {
  return (
    <span
      className={cn(
        "size-2.5 rounded-full",
        hasError
          ? "bg-destructive"
          : status === "running"
            ? "bg-success animate-pulse-indicator"
            : "bg-muted-foreground/50"
      )}
    />
  );
}

interface LogsPanelProps {
  title: string;
  logs: string[];
  onClear: () => void;
  scrollRef: React.RefObject<HTMLDivElement | null>;
}

function LogsPanel({ title, logs, onClear, scrollRef }: LogsPanelProps) {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col min-h-0">
      <div className="flex items-center justify-between mb-2">
        <span className="text-sm font-medium">{title}</span>
        <GlassIconButton
          onClick={onClear}
          title={t("Clear logs")}
          className="size-7"
        >
          <Trash2 className="size-3.5" />
        </GlassIconButton>
      </div>
      <div className="flex-1 min-h-0 overflow-auto rounded-md bg-muted p-3 font-mono text-xs">
        {logs.length === 0 ? (
          <span className="text-muted-foreground">{t("No logs yet")}</span>
        ) : (
          <>
            {logs.map((line, i) => (
              <div key={i} className="whitespace-pre-wrap break-all">
                {line}
              </div>
            ))}
            <div ref={scrollRef} />
          </>
        )}
      </div>
    </div>
  );
}
