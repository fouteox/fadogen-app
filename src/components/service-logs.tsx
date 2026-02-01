import { useCallback } from "react";
import { LogsViewer } from "@/components/logs-viewer";
import { clearServiceLogs, getServiceLogs } from "@/lib/api";

interface ServiceLogsProps {
  serviceId: string;
}

export function ServiceLogs({ serviceId }: ServiceLogsProps) {
  const getLogs = useCallback(() => getServiceLogs(serviceId), [serviceId]);
  const clearLogs = useCallback(() => clearServiceLogs(serviceId), [serviceId]);

  return (
    <LogsViewer
      getLogs={getLogs}
      clearLogs={clearLogs}
      eventChannel={`service:log:${serviceId}`}
    />
  );
}
