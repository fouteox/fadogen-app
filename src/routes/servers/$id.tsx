import { useEffect, useState } from "react";
import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Trash2 } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Button } from "@/components/ui/button";
import { Spinner } from "@/components/ui/spinner";
import { FormError } from "@/components/ui/form-error";
import { LogsViewer } from "@/components/logs-viewer";
import { ServerStatusBadge } from "@/components/servers/server-status-badge";
import { ConfigureDnsDialog } from "@/components/servers/configure-dns-dialog";
import { DeleteServerDialog } from "@/components/servers/delete-server-dialog";
import { serverQueries } from "@/lib/queries/servers";
import {
  useServer,
  useProvisionServer,
  useReprovisionServer,
  useCancelProvisioning,
  useResolveServerIp,
} from "@/hooks/queries/use-servers";
import { useProviders } from "@/hooks/queries/use-integrations";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import {
  useProvisioningStore,
  useProvisioningLogs,
  useProvisioningProgress,
  useProvisioningStarted,
} from "@/stores/provisioning";
import { getProviderDisplayName } from "@/lib/integrations";
import { getErrorMessage } from "@/lib/utils";
import { SERVER_STATUS, TEAM_ROLE } from "@/types";

export const Route = createFileRoute("/servers/$id")({
  loader: ({ context: { queryClient } }) => queryClient.ensureQueryData(serverQueries.list()),
  component: ServerDetailPage,
});

function ServerDetailPage() {
  const { id } = Route.useParams();
  const { t } = useTranslation();
  const navigate = useNavigate();

  const { data: server } = useServer(id);
  const { data: providers = [] } = useProviders();
  const currentTeam = useCurrentTeam();
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  const provision = useProvisionServer();
  const reprovision = useReprovisionServer();
  const cancel = useCancelProvisioning();

  const logs = useProvisioningLogs(id);
  const progress = useProvisioningProgress(id);
  const startedHere = useProvisioningStarted(id);
  const hasLogs = logs.length > 0;

  const [dnsOpen, setDnsOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);

  // Poll the provider for the IP while the server is still `waiting_for_ip`
  // (admins only). Reuses the shared query, so the list card and this page don't
  // double-poll. Once resolved, the status flips to `created` and auto-start fires.
  useResolveServerIp(server ?? { id, status: SERVER_STATUS.READY }, isAdmin);

  const isProvisioned = !!server && server.managedUsername !== null;
  const isWaitingForIp = server?.status === SERVER_STATUS.WAITING_FOR_IP;
  const pending = provision.isPending || reprovision.isPending;

  // A `provisioning` status with no live run on this client (no local pending
  // mutation, no buffered logs, never started here) is an orphan left by an app
  // quit/crash mid-run: the backend run map is empty, so Cancel is a no-op. Treat
  // it as recoverable (offer Retry) rather than a stuck spinner.
  const isOrphaned =
    server?.status === SERVER_STATUS.PROVISIONING && !startedHere && !pending && !hasLogs;

  // A run is in flight if the blob says so (durable across navigation) or a local
  // mutation is still pending (covers the gap before the status flips) — but not
  // when the `provisioning` status is a stale orphan.
  const running = (server?.status === SERVER_STATUS.PROVISIONING && !isOrphaned) || pending;

  // The first provisioning can be retried whenever it ended without provisioning
  // the server: a persisted `failed` status, an in-session mutation error that
  // never reached `failed` (early/precondition errors), or an orphaned run.
  const isFailed =
    !running &&
    !isProvisioned &&
    (server?.status === SERVER_STATUS.FAILED ||
      isOrphaned ||
      provision.isError ||
      reprovision.isError);

  // Auto-start the first provisioning as soon as the server is ready for it: a
  // freshly added custom server (`ready`), or a cloud server whose IP just
  // resolved (`created`). The store's `started` set + the imperative re-check
  // make this fire exactly once across StrictMode and page remounts; the backend
  // is single-flight as a backstop. The run keeps going on the backend even if
  // the user navigates away.
  useEffect(() => {
    if (!isAdmin || !server || server.managedUsername !== null) return;
    if (server.status !== SERVER_STATUS.CREATED && server.status !== SERVER_STATUS.READY) {
      return;
    }
    const store = useProvisioningStore.getState();
    if (store.started.has(server.id)) return;
    store.markStarted(server.id);
    store.clear(server.id);
    provision.mutate(server.id);
  }, [isAdmin, server?.id, server?.status, server?.managedUsername]);

  if (!server) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Server")} showBack />
        <div className="flex flex-1 items-center justify-center px-4">
          <p className="text-muted-foreground text-sm">{t("This server no longer exists.")}</p>
        </div>
      </div>
    );
  }

  const providerLabel =
    server.provider === null ? t("Custom SSH") : getProviderDisplayName(providers, server.provider);

  const error = provision.error
    ? getErrorMessage(provision.error, t("Provisioning failed"))
    : reprovision.error
      ? getErrorMessage(reprovision.error, t("Re-provisioning failed"))
      : isOrphaned
        ? t("Provisioning was interrupted. Start it again.")
        : isFailed
          ? t("Provisioning failed. Try again.")
          : null;

  function startRun(run: () => void) {
    const store = useProvisioningStore.getState();
    store.clear(id);
    store.markStarted(id);
    run();
  }

  function handleRetry() {
    provision.reset();
    startRun(() => provision.mutate(id));
  }

  function handleReprovision() {
    reprovision.reset();
    startRun(() => reprovision.mutate(id));
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <Toolbar
        title={server.name}
        showBack
        actions={
          isAdmin && (
            <GlassIconButton onClick={() => setDeleteOpen(true)} title={t("Delete server")}>
              <Trash2 className="size-4" />
            </GlassIconButton>
          )
        }
      />

      <div className="flex min-h-0 flex-1 flex-col gap-4 px-6 pb-6">
        {/* Summary */}
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5 text-sm">
          <span className="text-muted-foreground">{providerLabel}</span>
          {server.ip && (
            <span className="text-muted-foreground font-mono text-xs">{server.ip}</span>
          )}
          <ServerStatusBadge status={server.status} managedUsername={server.managedUsername} />
        </div>

        {isWaitingForIp ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 text-center">
            <Spinner className="size-6" />
            <p className="text-muted-foreground text-sm">
              {t("Waiting for the provider to assign an IP address...")}
            </p>
          </div>
        ) : (
          <div className="flex min-h-0 flex-1 flex-col gap-4">
            {(running || progress) && (
              <p className="text-muted-foreground truncate text-sm" aria-live="polite">
                {progress || t("Starting...")}
              </p>
            )}

            {running || hasLogs ? (
              <LogsViewer logs={logs} title={t("Provisioning logs")} />
            ) : (
              <div className="flex-1" />
            )}

            <FormError message={error} />
            {isProvisioned &&
              !running &&
              !error &&
              (provision.isSuccess || reprovision.isSuccess) && (
                <p className="text-success text-sm">{t("Server provisioned successfully.")}</p>
              )}
          </div>
        )}

        {/* Actions */}
        {isAdmin && !isWaitingForIp && (
          <div className="flex flex-wrap items-center gap-2">
            {running ? (
              <Button
                variant="outline"
                onClick={() => cancel.mutate(id)}
                disabled={cancel.isPending}
              >
                {t("Cancel provisioning")}
              </Button>
            ) : isProvisioned ? (
              <>
                <Button onClick={handleReprovision}>{t("Re-provision")}</Button>
                {server.tunnel === null && (
                  <Button variant="outline" onClick={() => setDnsOpen(true)}>
                    {t("Configure DNS provider")}
                  </Button>
                )}
              </>
            ) : isFailed ? (
              <Button onClick={handleRetry}>{t("Retry")}</Button>
            ) : (
              <Button disabled>
                <Spinner className="size-4" />
                {t("Provisioning...")}
              </Button>
            )}
          </div>
        )}
      </div>

      <ConfigureDnsDialog server={server} open={dnsOpen} onOpenChange={setDnsOpen} />
      <DeleteServerDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        server={server}
        onSuccess={() => navigate({ to: "/servers" })}
      />
    </div>
  );
}
