import { useState, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Trash2 } from "lucide-react";
import { GlassIconButton } from "@/components/GlassIconButton";
import { Skeleton } from "@/components/ui/skeleton";
import { clearServiceLogs, getServiceLogs } from "@/lib/api";

interface ServiceLogsProps {
  serviceId: string;
}

export function ServiceLogs({ serviceId }: ServiceLogsProps) {
  const { t } = useTranslation();
  const [logs, setLogs] = useState<string[]>([]);
  const [isLoading, setIsLoading] = useState(true);
  const containerRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    const loadLogs = async () => {
      try {
        const serviceLogs = await getServiceLogs(serviceId);
        setLogs(serviceLogs);
      } finally {
        setIsLoading(false);
      }
    };
    loadLogs();
  }, [serviceId]);

  useEffect(() => {
    let unlisten: UnlistenFn | null = null;

    const setupListener = async () => {
      unlisten = await listen<string>(`service:log:${serviceId}`, (event) => {
        setLogs((prev) => [...prev, event.payload]);
      });
    };

    setupListener();

    return () => {
      if (unlisten) unlisten();
    };
  }, [serviceId]);

  useEffect(() => {
    if (containerRef.current) {
      containerRef.current.scrollTop = containerRef.current.scrollHeight;
    }
  }, [logs]);

  const handleClearLogs = async () => {
    await clearServiceLogs(serviceId);
    setLogs([]);
  };

  if (isLoading) {
    return <Skeleton className="h-64 w-full rounded-lg" />;
  }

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
