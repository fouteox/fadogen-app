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

  const follow = useRef(true);

  // Auto-scroll to follow new logs only while the user is already at the bottom.
  // If they have scrolled up to read earlier output, preserve their position.
  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    if (!logs.length) follow.current = true;
    const selection = window.getSelection();
    if (
      follow.current &&
      !(selection && !selection.isCollapsed && el.contains(selection.anchorNode))
    ) {
      el.scrollTop = el.scrollHeight;
    }
  }, [logs]);

  return (
    <div className="flex min-h-28 flex-1 flex-col">
      <div className="flex items-center justify-between mb-2">
        <h3 className="text-sm font-medium">{title ?? t("Logs")}</h3>
        {onClear && (
          <GlassIconButton
            onClick={onClear}
            disabled={logs.length === 0}
            title={t("Clear logs")}
            className="size-7"
          >
            <Trash2 className="size-3.5" />
          </GlassIconButton>
        )}
      </div>
      <div
        ref={containerRef}
        role="region"
        aria-label={title ?? t("Logs")}
        tabIndex={0}
        onScroll={(event) => {
          const el = event.currentTarget;
          follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
        }}
        className="min-h-0 flex-1 overflow-auto rounded-lg border bg-muted/40 p-3 font-mono text-xs leading-relaxed focus-visible:outline-2 focus-visible:-outline-offset-2"
      >
        {logs.length === 0 ? (
          <p className="flex h-full items-center justify-center font-sans text-sm text-muted-foreground">
            {t("No logs available")}
          </p>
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
