import { LogsViewer } from "@/components/logs-viewer";
import { clearServiceLogs, getServiceLogs } from "@/lib/api";
import { serviceLogKeys } from "@/lib/query-keys";
import { useQueryLiveLogs } from "@/hooks/use-query-live-logs";

interface ServiceLogsProps {
  serviceId: string;
}

export function ServiceLogs({ serviceId }: ServiceLogsProps) {
  const { logs, clearLogs } = useQueryLiveLogs({
    queryKey: serviceLogKeys.logs(serviceId),
    queryFn: () => getServiceLogs(serviceId),
    eventChannel: `service:log:${serviceId}`,
    clearFn: () => clearServiceLogs(serviceId),
  });

  return <LogsViewer logs={logs} onClear={clearLogs} />;
}
