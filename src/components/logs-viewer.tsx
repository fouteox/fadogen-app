import { useEffect, useLayoutEffect, useRef, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { GlassIconButton } from "@/components/glass-icon-button";

interface LogsViewerProps {
  logs: string[];
  position?: {
    name: string;
    offsets: Map<string, number>;
    onFollowChange?: (following: boolean) => void;
  };
  region?: RefObject<HTMLDivElement | null>;
  onClear?: () => void;
  title?: string;
  embedded?: boolean;
  empty?: string;
}

export function LogsViewer({
  logs,
  onClear,
  title,
  embedded,
  empty,
  region,
  position,
}: LogsViewerProps) {
  const { t } = useTranslation();
  const fallback = useRef<HTMLDivElement>(null);
  const containerRef = region ?? fallback;

  const follow = useRef(true);
  const offsets = position?.offsets;
  const name = position?.name;
  const noLogs = logs.length === 0;
  useLayoutEffect(() => {
    const el = containerRef.current;
    if (!el || !offsets || !name) return;
    if (noLogs) offsets.delete(name);
    const top = offsets.get(name);
    follow.current = true;
    if (top !== undefined) {
      el.scrollTop = top;
      follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
    }
  }, [containerRef, offsets, name, noLogs]);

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
  }, [logs, containerRef]);

  return (
    <div className="flex min-h-28 flex-1 flex-col">
      {!embedded && (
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
      )}
      <div
        ref={containerRef}
        role="region"
        aria-label={title ?? t("Logs")}
        tabIndex={0}
        onScroll={(event) => {
          const el = event.currentTarget;
          const wasFollowing = follow.current;
          follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 24;
          if (offsets && name) {
            if (follow.current) offsets.delete(name);
            else offsets.set(name, el.scrollTop);
            if (wasFollowing !== follow.current) position?.onFollowChange?.(follow.current);
          }
        }}
        className={
          embedded
            ? "min-h-0 flex-1 overflow-auto bg-zinc-50 px-6 py-3 font-mono text-[13px] leading-5 [font-variant-ligatures:none] focus-visible:outline-2 focus-visible:-outline-offset-2 dark:bg-[#17181c]"
            : "min-h-0 flex-1 overflow-auto rounded-lg border bg-muted/40 p-3 font-mono text-xs leading-relaxed focus-visible:outline-2 focus-visible:-outline-offset-2"
        }
      >
        {logs.length === 0 ? (
          <p className="flex h-full items-center justify-center font-sans text-sm text-muted-foreground">
            {empty ?? t("No logs available")}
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
