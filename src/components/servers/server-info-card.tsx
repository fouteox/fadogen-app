import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { Card, CardTitle } from "@/components/ui/card";
import { Badge } from "@/components/ui/badge";
import { ServerStatusBadge } from "@/components/servers/server-status-badge";
import { useServerProviderLabel } from "@/hooks/use-server-provider-label";
import { formatShortDate } from "@/lib/utils";
import type { Server } from "@/types";

interface ServerInfoCardProps {
  server: Server;
}

/** One label/value row of the details grid. */
function InfoRow({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="min-w-0">{children}</dd>
    </>
  );
}

/** Static facts about a provisioned server: origin, address, access and DNS. */
export function ServerInfoCard({ server }: ServerInfoCardProps) {
  const { t } = useTranslation();
  const providerLabel = useServerProviderLabel(server);

  const sshHostname = server.tunnel
    ? `${server.tunnel.sshSubdomain}.${server.tunnel.zoneName}`
    : null;
  const dnsProviders = server.dnsProviders ?? [];

  return (
    <Card className="gap-4 p-4">
      <CardTitle className="text-sm">{t("Server details")}</CardTitle>
      <dl className="grid grid-cols-[auto_1fr] gap-x-6 gap-y-2.5 text-sm">
        <InfoRow label={t("Provider")}>{providerLabel}</InfoRow>

        <InfoRow label={t("IP address")}>
          <span className="font-mono text-xs">{server.ip}</span>
        </InfoRow>

        <InfoRow label={t("Status")}>
          <ServerStatusBadge status={server.status} managedUsername={server.managedUsername} />
        </InfoRow>

        <InfoRow label={t("SSH access")}>
          {sshHostname ? (
            <span className="font-mono text-xs">
              {t("Cloudflare Tunnel")} · {sshHostname}
            </span>
          ) : (
            t("Direct (port {{port}})", { port: server.port ?? 22 })
          )}
        </InfoRow>

        {/* DNS resolvers only concern a directly-reachable server; a tunnel
            server terminates TLS at Cloudflare's edge. Configuring one is
            disabled until site deployment, so surface the reason instead of
            an action. */}
        {server.tunnel === null && (
          <InfoRow label={t("DNS providers")}>
            <div className="flex flex-wrap items-center gap-1.5">
              {dnsProviders.map((code) => (
                <Badge key={code} variant="secondary" className="text-[11px]">
                  {code}
                </Badge>
              ))}
              <span className="text-muted-foreground text-xs">
                {t("Configuration will be available with site deployment.")}
              </span>
            </div>
          </InfoRow>
        )}

        <InfoRow label={t("Added")}>{formatShortDate(server.createdAt)}</InfoRow>
      </dl>
    </Card>
  );
}
