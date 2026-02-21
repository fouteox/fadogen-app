import { useQuery } from "@tanstack/react-query";
import { LogsViewer } from "@/components/logs-viewer";
import { clearServiceLogs, getServiceLogs } from "@/lib/api";
import { serviceLogKeys } from "@/lib/query-keys";

interface ServiceLogsProps {
  serviceId: string;
}

export function ServiceLogs({ serviceId }: ServiceLogsProps) {
  const logsQuery = useQuery({
    queryKey: serviceLogKeys.logs(serviceId),
    queryFn: () => getServiceLogs(serviceId),
  });

  return (
    <LogsViewer
      initialLogs={logsQuery.data ?? []}
      clearLogs={() => clearServiceLogs(serviceId)}
      eventChannel={`service:log:${serviceId}`}
    />
  );
}
