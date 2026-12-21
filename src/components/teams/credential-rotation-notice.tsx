import { ErrorBanner } from "@/components/error-banner";
import { getErrorMessage } from "@/lib/utils";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { error as logError } from "@tauri-apps/plugin-log";
import { toast } from "sonner";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  ShieldAlert,
  KeyRound,
  ExternalLink,
  Check,
  Loader2,
  RotateCw,
  Server as ServerIcon,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { IntegrationDialog } from "@/components/integrations/integration-dialog";
import { useAcknowledgeCredentialRotation } from "@/hooks/queries/use-teams";
import { useRetryServerRotation } from "@/hooks/queries/use-servers";
import { getProviderDisplayName, PROVIDER_TOKEN_URLS } from "@/lib/integrations";
import type { ProviderInfo } from "@/lib/integrations";
import type { Integration, Server, Team } from "@/types";

interface CredentialRotationNoticeProps {
  team: Team;
  providers: ProviderInfo[];
}

/**
 * Post-removal credential-rotation guide. A removed member already decrypted
 * every team secret, so the signing-key rotation does not revoke the real
 * provider tokens / SSH keys they hold. This notice walks an admin through
 * rotating the exposed credentials and clears the flag once acknowledged.
 */
export function CredentialRotationNotice({ team, providers }: CredentialRotationNoticeProps) {
  const { t } = useTranslation();
  const acknowledge = useAcknowledgeCredentialRotation();
  const retryRotation = useRetryServerRotation();
  const [rotating, setRotating] = useState<Integration | null>(null);
  const [retryingId, setRetryingId] = useState<string | null>(null);

  if (!team.rotationRequired) return null;

  const rotatingProvider = rotating
    ? (providers.find((p) => p.type === rotating.provider) ?? null)
    : null;

  // Only servers with a rotation status are actionable here: provisioned servers
  // being rotated over SSH. Unprovisioned servers had their exposed keypairs
  // silently regenerated in the blob on removal, so there is nothing to show.
  const rotatingServers = team.servers.filter((s) => s.rotation != null);
  // The backend refuses to acknowledge while any server SSH rotation is still
  // running or failed, so mirror that here instead of surfacing an error.
  const serversUnsettled = rotatingServers.some(
    (s) => s.rotation === "pending" || s.rotation === "in_progress" || s.rotation === "failed",
  );

  const handleAcknowledge = () => {
    acknowledge.mutate(
      { teamId: team.id },
      { onError: (err) => void logError(`Failed to acknowledge credential rotation: ${err}`) },
    );
  };

  const handleRetryRotation = (serverId: string) => {
    setRetryingId(serverId);
    retryRotation.mutate(serverId, {
      onError: (err) => void logError(`Failed to retry server rotation: ${err}`),
      onSettled: () => setRetryingId(null),
    });
  };

  return (
    <div className="border-destructive/30 bg-destructive/5 flex flex-col gap-4 rounded-lg border p-4">
      <div className="flex items-start gap-3" role="alert">
        <ShieldAlert className="text-destructive mt-0.5 size-5 shrink-0" />
        <div className="flex flex-col gap-1">
          <h3 className="text-destructive font-medium">{t("Credential rotation required")}</h3>
          <p className="text-muted-foreground text-sm">
            {t(
              "A member was removed. They already decrypted every team secret, and rotating the signing key does not revoke the real credentials. Rotate the tokens and keys below to cut off their future access.",
            )}
          </p>
        </div>
      </div>

      {team.integrations.length > 0 && (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-2 text-sm font-medium">
            <KeyRound className="size-4" />
            {t("API tokens")}
          </div>
          <ul className="flex flex-col gap-2">
            {team.integrations.map((integration) => {
              const done = integration.rotation === "done";
              return (
                <li
                  key={integration.id}
                  className="bg-background flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2 text-sm"
                >
                  <span className="flex items-center gap-2">
                    {getProviderDisplayName(providers, integration.provider)}
                    {done ? (
                      <Badge variant="secondary" className="text-success gap-1">
                        <Check className="size-3" />
                        {t("Rotated")}
                      </Badge>
                    ) : (
                      <Badge variant="outline" className="text-destructive border-destructive/40">
                        {t("To rotate")}
                      </Badge>
                    )}
                  </span>
                  <span className="flex shrink-0 items-center gap-1">
                    <Button
                      variant="ghost"
                      size="sm"
                      aria-label={
                        t("Dashboard") +
                        " " +
                        getProviderDisplayName(providers, integration.provider)
                      }
                      onClick={() =>
                        void openUrl(PROVIDER_TOKEN_URLS[integration.provider]).catch(() =>
                          toast.error(t("Failed to open URL")),
                        )
                      }
                    >
                      {t("Dashboard")}
                      <ExternalLink className="size-3" />
                    </Button>
                    <Button
                      variant="outline"
                      size="sm"
                      aria-label={
                        (done ? t("Rotate again") : t("Rotate token")) +
                        " " +
                        getProviderDisplayName(providers, integration.provider)
                      }
                      onClick={() => setRotating(integration)}
                    >
                      {done ? t("Rotate again") : t("Rotate token")}
                    </Button>
                  </span>
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {rotatingServers.length > 0 && (
        <div className="flex flex-col gap-2">
          <div className="flex items-center gap-2 text-sm font-medium">
            <ServerIcon className="size-4" />
            {t("Server SSH keys")}
          </div>
          <p className="text-muted-foreground text-sm">
            {t(
              "These servers' SSH keys and Cloudflare tunnel tokens are rotated automatically in the background.",
            )}
          </p>
          <ul className="flex flex-col gap-2">
            {rotatingServers.map((server) => (
              <li
                key={server.id}
                className="bg-background flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2 text-sm"
              >
                <span className="flex min-w-0 flex-col">
                  <span className="truncate">{server.name}</span>
                  <span className="text-muted-foreground font-mono text-xs">{server.ip}</span>
                </span>
                <ServerRotationStatus
                  rotation={server.rotation}
                  error={server.rotationError}
                  onRetry={() => handleRetryRotation(server.id)}
                  retrying={retryingId === server.id}
                />
              </li>
            ))}
          </ul>
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-muted-foreground text-xs">
          {serversUnsettled
            ? t("Server SSH-key rotations must finish before you can mark the rotation complete.")
            : t(
                "Once every credential is rotated, mark the rotation complete to clear this notice.",
              )}
        </p>
        <Button
          size="sm"
          onClick={handleAcknowledge}
          disabled={acknowledge.isPending || serversUnsettled}
        >
          {t("Mark rotation complete")}
        </Button>
      </div>

      {acknowledge.error && (
        <ErrorBanner
          error={getErrorMessage(acknowledge.error, t("Operation failed"))}
          onDismiss={acknowledge.reset}
        />
      )}
      {retryRotation.error && (
        <ErrorBanner
          error={getErrorMessage(retryRotation.error, t("Operation failed"))}
          onDismiss={retryRotation.reset}
        />
      )}
      {rotating && rotatingProvider && (
        <IntegrationDialog
          open
          onOpenChange={(open) => !open && setRotating(null)}
          provider={rotatingProvider}
          integration={rotating}
        />
      )}
    </div>
  );
}

/**
 * Per-server SSH-key rotation status. Provisioned servers move
 * pending → in_progress → done automatically; a failed rotation is retryable.
 * An unprovisioned server (`rotation` null) has no deployed keys to rotate over
 * SSH, so it shows nothing.
 */
function ServerRotationStatus({
  rotation,
  error,
  onRetry,
  retrying,
}: {
  rotation: Server["rotation"];
  error: Server["rotationError"];
  onRetry: () => void;
  retrying: boolean;
}) {
  const { t } = useTranslation();

  switch (rotation) {
    case "done":
      return (
        <Badge variant="secondary" className="text-success gap-1">
          <Check className="size-3" />
          {t("Rotated")}
        </Badge>
      );
    case "in_progress":
      return (
        <Badge variant="outline" className="gap-1">
          <Loader2 className="size-3 animate-spin" />
          {t("Rotating…")}
        </Badge>
      );
    case "pending":
      return (
        <Badge variant="outline" className="text-destructive border-destructive/40">
          {t("To rotate")}
        </Badge>
      );
    case "failed":
      return (
        <span className="flex shrink-0 items-center gap-2">
          <Badge
            variant="outline"
            className="text-destructive border-destructive/40"
            title={error ?? undefined}
          >
            {t("Rotation failed")}
          </Badge>
          <Button variant="outline" size="sm" onClick={onRetry} disabled={retrying}>
            <RotateCw className="size-3" />
            {t("Retry")}
          </Button>
        </span>
      );
    default:
      return null;
  }
}
