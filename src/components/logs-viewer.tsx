import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { GlassIconButton } from "@/components/glass-icon-button";

interface LogsViewerProps {
  logs: string[];
  onClear?: () => void;
  title?: string;
}

export function LogsViewer({ logs, onClear, title }: LogsViewerProps) {
  const { t } = useTranslation();
  const containerRef = useRef<HTMLDivElement>(null);

  // Auto-scroll to follow new logs only while the user is already at the bottom.
  // If they have scrolled up to read earlier output, preserve their position.
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const distanceFromBottom = el.scrollHeight - el.scrollTop - el.clientHeight;
    const isNearBottom = distanceFromBottom < 24;
    if (isNearBottom) {
      el.scrollTop = el.scrollHeight;
    }
  }, [logs]);

  return (
    <div className="flex flex-1 flex-col min-h-0">
      <div className="flex items-center justify-between mb-2">
        <h3 className="text-sm font-medium">{title ?? t("Logs")}</h3>
        {onClear && (
          <GlassIconButton onClick={onClear} title={t("Clear logs")} className="size-7">
            <Trash2 className="size-3.5" />
          </GlassIconButton>
        )}
      </div>
      <div
        ref={containerRef}
        className="flex-1 min-h-0 overflow-auto rounded-md bg-muted p-3 font-mono text-xs"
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
