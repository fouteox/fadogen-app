import { ServerInfoCard } from "@/components/servers/server-info-card";
import { ServerSitesSection } from "@/components/servers/server-sites-section";
import type { Server } from "@/types";

interface ServerOverviewProps {
  server: Server;
  isAdmin: boolean;
}

/**
 * The dedicated page for a provisioned, healthy server: its details and the
 * sites deployed to it.
 */
export function ServerOverview({ server, isAdmin }: ServerOverviewProps) {
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto pt-2">
      <ServerInfoCard server={server} />
      {isAdmin && <ServerSitesSection key={server.id} server={server} />}
    </div>
  );
}
