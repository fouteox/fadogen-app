import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { LogsViewer } from "@/components/logs-viewer";
import { modeQueries } from "@/lib/queries/mode";

/** `mailpit.service` → `mailpit`, the name shown to the developer. */
export function unitDisplayName(service: string): string {
  return service.replace(/\.service$/, "");
}

/**
 * Journal of one Spin Unit service as systemd keeps it in the Machine,
 * polled while displayed. The service name is validated backend-side
 * against the observable Units (static catalog plus deposited project pods).
 */
export function UnitLogsViewer({ service }: { service: string }) {
  const { t } = useTranslation();
  const { data } = useQuery(modeQueries.unitLogs(service));

  return (
    <LogsViewer title={t("{{unit}} Logs", { unit: unitDisplayName(service) })} logs={data ?? []} />
  );
}
