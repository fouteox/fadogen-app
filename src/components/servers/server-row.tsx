import { Link } from "@tanstack/react-router";
import { ChevronRight, Server as ServerIcon } from "lucide-react";
import { ProviderIcon } from "@/components/integrations/provider-icon";
import { ServerStatusBadge } from "@/components/servers/server-status-badge";
import { useServerProviderLabel } from "@/hooks/use-server-provider-label";
import { useResolveServerIp } from "@/hooks/queries/use-servers";
import type { Server } from "@/types";

interface ServerRowProps {
  server: Server;
  /** Whether the viewer can manage servers — gates the admin-only IP polling. */
  isAdmin: boolean;
}

/**
 * A full-width, clickable list row for one server — the same navigate-into
 * pattern as the projects list. The provider logo (or a neutral glyph for a
 * custom SSH host) anchors a name + "provider · IP" line, with the lifecycle
 * status on the right.
 */
export function ServerRow({ server, isAdmin }: ServerRowProps) {
  const providerLabel = useServerProviderLabel(server);

  // Admins poll the provider for a freshly created server's address so the row
  // reflects the IP even before its page is opened.
  useResolveServerIp(server, isAdmin);

  return (
    <Link
      to="/servers/$id"
      params={{ id: server.id }}
      className="group relative block w-full text-left"
    >
      <div className="absolute inset-x-2 inset-y-0.5 rounded-md bg-transparent transition-colors duration-150 group-hover:bg-foreground/5" />

      <div className="relative flex items-center gap-3 px-4 py-2.5">
        {server.provider ? (
          <ProviderIcon type={server.provider} className="size-7 shrink-0" />
        ) : (
          <ServerIcon className="text-muted-foreground size-7 shrink-0 p-0.5" strokeWidth={1.5} />
        )}

        <div className="flex min-w-0 flex-col">
          <span className="truncate text-sm font-medium">{server.name}</span>
          <span className="text-muted-foreground truncate text-xs">
            {providerLabel}
            {server.ip && ` · ${server.ip}`}
          </span>
        </div>

        <span className="flex-1" />

        <ServerStatusBadge status={server.status} managedUsername={server.managedUsername} />
        <ChevronRight className="size-4 shrink-0 text-foreground/30" />
      </div>
    </Link>
  );
}
