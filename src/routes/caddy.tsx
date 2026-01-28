import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useCallback, useEffect, useRef } from "react";
import { Play, Square, Loader2, AlertTriangle, Terminal, Trash2 } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { useCaddyStore } from "@/stores/caddy";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { cn } from "@/lib/utils";
import { CADDY_STATUS } from "@/types";

export const Route = createFileRoute("/caddy")({
  component: CaddyPage,
});

function CaddyPage() {
  const { t } = useTranslation();
  const {
    status,
    isLoading,
    error,
    logs,
    showLogs,
    initialize,
    start,
    stop,
    addLog,
    clearLogs,
    toggleLogs,
  } = useCaddyStore();
  const logsEndRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    initialize();
  }, [initialize]);

  // Listen for Caddy log events
  const handleLog = useCallback(
    (line: string) => {
      addLog(line);
    },
    [addLog]
  );
  useTauriEvent("caddy:log", handleLog);

  // Auto-scroll to bottom when new logs arrive
  useEffect(() => {
    if (showLogs && logsEndRef.current) {
      logsEndRef.current.scrollIntoView({ behavior: "smooth" });
    }
  }, [logs, showLogs]);

  const handleToggle = () => {
    if (status === CADDY_STATUS.RUNNING) {
      stop();
    } else {
      start();
    }
  };

  const toolbarActions = (
    <div className="flex items-center gap-1">
      <GlassIconButton
        onClick={toggleLogs}
        title={t("Logs")}
        className={showLogs ? "bg-accent" : ""}
      >
        <Terminal className="size-4" />
      </GlassIconButton>
      <GlassIconButton
        onClick={handleToggle}
        title={status === CADDY_STATUS.RUNNING ? t("Stop {{service}}", { service: "Caddy" }) : t("Start {{service}}", { service: "Caddy" })}
        className={isLoading ? "pointer-events-none opacity-50" : ""}
      >
        {isLoading ? (
          <Loader2 className="size-5 animate-spin" />
        ) : status === CADDY_STATUS.RUNNING ? (
          <Square className="size-4" />
        ) : (
          <Play className="size-4 ml-0.5" />
        )}
      </GlassIconButton>
    </div>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Caddy")} actions={toolbarActions} />
      <div className="flex flex-1 flex-col min-h-0 px-2">
        <div className="flex items-center gap-3">
          <StatusIndicator status={status} hasError={!!error} />
          <span className="text-sm">
            {error
              ? t("Error")
              : status === CADDY_STATUS.RUNNING
                ? t("Running")
                : t("Stopped")}
          </span>
        </div>

        {error && (
          <div className="mt-4 flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{error}</span>
          </div>
        )}

        {showLogs && (
          <div className="mt-4 flex flex-1 flex-col min-h-0">
            <div className="flex items-center justify-between mb-2">
              <span className="text-sm font-medium">{t("Logs")}</span>
              <GlassIconButton
                onClick={clearLogs}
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
                  <div ref={logsEndRef} />
                </>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

function StatusIndicator({
  status,
  hasError,
}: {
  status: string;
  hasError: boolean;
}) {
  return (
    <span
      className={cn(
        "size-2.5 rounded-full",
        hasError
          ? "bg-destructive"
          : status === CADDY_STATUS.RUNNING
            ? "bg-success animate-pulse-indicator"
            : "bg-muted-foreground/50"
      )}
    />
  );
}
