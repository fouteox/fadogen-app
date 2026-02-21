import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { GlassIconButton } from "@/components/glass-icon-button";
import { useLiveLogs } from "@/hooks/use-live-logs";
import { useTauriEvent } from "@/hooks/use-tauri-events";

interface LogsViewerProps {
  initialLogs: string[];
  clearLogs: () => Promise<unknown>;
  eventChannel: string;
}

export function LogsViewer({ initialLogs, clearLogs, eventChannel }: LogsViewerProps) {
  const { t } = useTranslation();
  const containerRef = useRef<HTMLDivElement>(null);
  const { logs, addLog, clearLogs: clearLiveLogs } = useLiveLogs(initialLogs);

  useTauriEvent<string>(eventChannel, addLog);

  useEffect(() => {
    if (containerRef.current) {
      containerRef.current.scrollTop = containerRef.current.scrollHeight;
    }
  }, [logs]);

  const handleClearLogs = async () => {
    await clearLogs();
    clearLiveLogs();
  };

  return (
    <div className="flex flex-col gap-2">
      <div className="flex items-center justify-between">
        <h3 className="text-sm font-medium">{t("Logs")}</h3>
        <GlassIconButton onClick={handleClearLogs} title={t("Clear logs")}>
          <Trash2 className="size-4" />
        </GlassIconButton>
      </div>
      <div
        ref={containerRef}
        className="h-64 overflow-y-auto rounded-lg border bg-muted/30 p-3 font-mono text-xs"
      >
        {logs.length === 0 ? (
          <p className="text-muted-foreground">{t("No logs available")}</p>
        ) : (
          logs.map((log, index) => (
            <div key={index} className="whitespace-pre-wrap break-all">
              {log}
            </div>
          ))
        )}
      </div>
    </div>
  );
}
