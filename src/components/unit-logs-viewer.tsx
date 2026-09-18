import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { LogsViewer } from "@/components/logs-viewer";
import { modeQueries } from "@/lib/queries/mode";
import { getErrorMessage } from "@/lib/utils";

/** `fadogen-network.service` → `fadogen-network`, the name shown to the developer. */
export function unitDisplayName(service: string): string {
  return service.replace(/\.service$/, "");
}

/**
 * Journal of one Fadogen Unit service as systemd keeps it in the Machine,
 * polled while displayed. The service name is validated backend-side
 * against the observed services (the static catalog, plus every deposited
 * project pod and the members beside it).
 */
export function UnitLogsViewer({ service }: { service: string }) {
  const { t } = useTranslation();
  const { data, isError, error } = useQuery(modeQueries.unitLogs(service));

  // A stopped Machine or a pod not deposited yet rejects the read: say so,
  // instead of a successful-looking empty journal.
  if (isError) {
    return (
      <p className="text-xs text-destructive">
        {getErrorMessage(error, t("The logs could not be read"))}
      </p>
    );
  }

  return (
    <LogsViewer title={t("{{unit}} Logs", { unit: unitDisplayName(service) })} logs={data ?? []} />
  );
}
