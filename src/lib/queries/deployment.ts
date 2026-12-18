import { queryOptions } from "@tanstack/react-query";
import { listHttpSites } from "@/lib/api";

export function siteQuery(teamId: string, serverId: string) {
  return queryOptions({
    queryKey: ["http-sites", teamId, serverId],
    queryFn: () => listHttpSites(serverId),
    retry: false,
  });
}
