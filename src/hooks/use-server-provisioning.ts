import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import {
  useCancelProvisioning,
  useProvisionServer,
  useResolveServerIp,
} from "@/hooks/queries/use-servers";
import {
  useProvisioningLogs,
  useProvisioningProgress,
  useProvisioningStarted,
  useProvisioningStore,
} from "@/stores/provisioning";
import {
  deriveFailure,
  deriveServerPhase,
  isRunActive,
  type ProvisioningSignals,
  type ServerPhase,
} from "@/lib/server-provisioning";
import { getErrorMessage } from "@/lib/utils";
import { SERVER_STATUS, type Server } from "@/types";

export interface ServerProvisioningController {
  phase: ServerPhase;
  /** Latest progress line of a live run. */
  progress: string;
  /** Buffered log lines of the current/last run. */
  logs: string[];
  /** Whether a real run is in flight and can be cancelled. */
  canCancel: boolean;
  /** A cancel request is in flight. */
  isCanceling: boolean;
  /** A translated failure message, present only in the `failed` phase. */
  failureMessage: string | null;
  /** Restart the first provisioning (after a failure). */
  retry: () => void;
  /** Cancel the in-flight run. */
  cancel: () => void;
}

/**
 * Owns the provisioning lifecycle of a single server: it derives the UI phase,
 * auto-starts the first run for admins, polls the provider for a pending IP,
 * exposes retry/cancel, and drops the buffered logs once provisioning completes.
 *
 * All run state (logs, progress, the "started here" flag) lives in the global
 * provisioning store so a run keeps streaming while the user navigates away and
 * is intact when they return.
 */
export function useServerProvisioning(
  server: Server | null,
  isAdmin: boolean,
): ServerProvisioningController {
  const { t } = useTranslation();
  const serverId = server?.id ?? "";

  const provision = useProvisionServer();
  const cancelProvisioning = useCancelProvisioning();

  const logs = useProvisioningLogs(serverId);
  const progress = useProvisioningProgress(serverId);
  const startedHere = useProvisioningStarted(serverId);

  // Poll the provider for the IP while the server is still `waiting_for_ip`
  // (admins only). Shares the query with the list card, so they don't double-poll.
  useResolveServerIp(server ?? { id: serverId, status: SERVER_STATUS.READY }, isAdmin);

  const isProvisioned = !!server && server.managedUsername !== null;

  const signals: ProvisioningSignals = {
    status: server?.status ?? SERVER_STATUS.READY,
    isProvisioned,
    startedHere,
    hasLogs: logs.length > 0,
    isMutating: provision.isPending,
    hasMutationError: provision.isError,
  };

  const phase = deriveServerPhase(signals);
  const failure = deriveFailure(signals);

  // Auto-start the first provisioning as soon as an admin opens a server ready
  // for it: a freshly added custom server (`ready`) or a cloud server whose IP
  // just resolved (`created`). The store's `started` set makes this fire exactly
  // once across StrictMode and remounts; the backend is single-flight as a
  // backstop, and the run continues even if the user navigates away.
  useEffect(() => {
    if (!isAdmin || !server || server.managedUsername !== null) return;
    if (server.status !== SERVER_STATUS.CREATED && server.status !== SERVER_STATUS.READY) return;
    const store = useProvisioningStore.getState();
    if (store.started.has(server.id)) return;
    store.markStarted(server.id);
    store.clear(server.id);
    provision.mutate(server.id);
  }, [isAdmin, server?.id, server?.status, server?.managedUsername]);

  // Once provisioning completes the buffered logs are no longer relevant: drop
  // them so the overview renders clean and the store doesn't retain stale output.
  useEffect(() => {
    if (isProvisioned && serverId) {
      useProvisioningStore.getState().clear(serverId);
    }
  }, [isProvisioned, serverId]);

  const failureMessage =
    failure === null
      ? null
      : failure === "error"
        ? getErrorMessage(provision.error, t("Provisioning failed"))
        : failure === "interrupted"
          ? t("Provisioning was interrupted. Start it again.")
          : t("Provisioning failed. Try again.");

  const retry = () => {
    if (!server) return;
    provision.reset();
    const store = useProvisioningStore.getState();
    store.clear(server.id);
    store.markStarted(server.id);
    provision.mutate(server.id);
  };

  const cancel = () => {
    if (server) cancelProvisioning.mutate(server.id);
  };

  return {
    phase,
    progress,
    logs,
    canCancel: isRunActive(signals),
    isCanceling: cancelProvisioning.isPending,
    failureMessage,
    retry,
    cancel,
  };
}
