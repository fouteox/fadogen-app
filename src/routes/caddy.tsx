import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useEffect } from "react";
import { Play, Square, Loader2, AlertTriangle } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { useCaddyStore } from "@/stores/caddy";
import { cn } from "@/lib/utils";

export const Route = createFileRoute("/caddy")({
  component: CaddyPage,
});

function CaddyPage() {
  const { t } = useTranslation();
  const { status, isLoading, error, initialize, start, stop } = useCaddyStore();

  useEffect(() => {
    initialize();
  }, [initialize]);

  const handleToggle = () => {
    if (status === "running") {
      stop();
    } else {
      start();
    }
  };

  const toolbarActions = (
    <GlassIconButton
      onClick={handleToggle}
      title={status === "running" ? t("Stop Caddy") : t("Start Caddy")}
      className={isLoading ? "pointer-events-none opacity-50" : ""}
    >
      {isLoading ? (
        <Loader2 className="size-5 animate-spin" />
      ) : status === "running" ? (
        <Square className="size-4" />
      ) : (
        <Play className="size-4 ml-0.5" />
      )}
    </GlassIconButton>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Caddy")} actions={toolbarActions} />
      <div className="flex-1 p-4">
        <div className="flex items-center gap-3">
          <StatusIndicator status={status} hasError={!!error} />
          <span className="text-sm">
            {error
              ? t("Error")
              : status === "running"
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
          : status === "running"
            ? "bg-success animate-pulse-indicator"
            : "bg-muted-foreground/50"
      )}
    />
  );
}
