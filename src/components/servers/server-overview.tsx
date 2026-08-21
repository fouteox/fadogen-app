import { useState } from "react";
import { ServerInfoCard } from "@/components/servers/server-info-card";
import { ServerSitesSection } from "@/components/servers/server-sites-section";
import { ConfigureDnsDialog } from "@/components/servers/configure-dns-dialog";
import type { Server } from "@/types";

interface ServerOverviewProps {
  server: Server;
  /** Whether the current user can manage the server (configure DNS, etc.). */
  isAdmin: boolean;
}

/**
 * The dedicated page for a provisioned, healthy server: its details and the
 * sites deployed to it. Management actions are surfaced inline within their
 * relevant section (e.g. DNS configuration next to the configured providers).
 */
export function ServerOverview({ server, isAdmin }: ServerOverviewProps) {
  const [dnsOpen, setDnsOpen] = useState(false);

  // DNS resolvers are only meaningful on a directly-reachable server; a tunnel
  // server terminates TLS at Cloudflare's edge and serves plain HTTP.
  const canConfigureDns = isAdmin && server.tunnel === null;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pt-2">
      <ServerInfoCard
        server={server}
        onConfigureDns={canConfigureDns ? () => setDnsOpen(true) : undefined}
      />
      <ServerSitesSection />

      {canConfigureDns && (
        <ConfigureDnsDialog server={server} open={dnsOpen} onOpenChange={setDnsOpen} />
      )}
    </div>
  );
}
