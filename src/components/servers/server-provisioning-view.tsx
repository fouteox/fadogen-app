import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { FormError } from "@/components/ui/form-error";
import { LogsViewer } from "@/components/logs-viewer";
import { ServerStatusBadge } from "@/components/servers/server-status-badge";
import { useServerProviderLabel } from "@/hooks/use-server-provider-label";
import type { ServerProvisioningController } from "@/hooks/use-server-provisioning";
import type { Server } from "@/types";

interface ServerProvisioningViewProps {
  server: Server;
  provisioning: ServerProvisioningController;
  /** Whether the current user can act on the run (start/cancel). */
  isAdmin: boolean;
}

/** Compact provider · IP · status header, shown above the run output. */
function SummaryLine({ server }: { server: Server }) {
  const providerLabel = useServerProviderLabel(server);
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-sm">
      <span className="text-muted-foreground">{providerLabel}</span>
      {server.ip && <span className="text-muted-foreground font-mono text-xs">{server.ip}</span>}
      <ServerStatusBadge status={server.status} managedUsername={server.managedUsername} />
    </div>
  );
}

/**
 * Renders a server that is not yet provisioned: waiting for its IP, a live
 * provisioning run (progress + streamed logs + cancel), or a failed run (logs +
 * error + retry). The provisioned state is handled by {@link ServerOverview}.
 */
export function ServerProvisioningView({
  server,
  provisioning,
  isAdmin,
}: ServerProvisioningViewProps) {
  const { t } = useTranslation();
  const { phase, progress, logs, canCancel, isCanceling, failureMessage, retry, cancel } =
    provisioning;

  if (phase === "waiting-for-ip") {
    return (
      <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pt-2">
        <SummaryLine server={server} />
        <div className="flex flex-1 flex-col items-center justify-center gap-3 text-center">
          <Spinner className="size-6" />
          <p role="status" className="text-muted-foreground text-sm">
            {t("Waiting for the provider to assign an IP address...")}
          </p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pt-2">
      <SummaryLine server={server} />

      {/* Live progress is shown only for an actually-active run, never to a
          member idly viewing a not-yet-provisioned server, who has no run. */}
      {canCancel && (
        <p className="text-muted-foreground [overflow-wrap:anywhere] text-sm" aria-live="polite">
          {progress || t("Starting...")}
        </p>
      )}

      {logs.length > 0 ? (
        <LogsViewer logs={logs} title={t("Provisioning logs")} />
      ) : (
        <div className="flex-1" />
      )}

      {phase === "failed" && <FormError message={failureMessage} />}

      {isAdmin && (
        <div className="flex flex-wrap items-center gap-2">
          {canCancel ? (
            <Button variant="outline" onClick={cancel} disabled={isCanceling}>
              {t("Cancel provisioning")}
            </Button>
          ) : phase === "failed" ? (
            <Button onClick={retry}>{t("Retry")}</Button>
          ) : (
            <Button disabled>
              <Spinner className="size-4" />
              {t("Provisioning...")}
            </Button>
          )}
        </div>
      )}
    </div>
  );
}
