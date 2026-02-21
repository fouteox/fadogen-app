import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { teamKeys } from "@/lib/query-keys";

export const teamQueries = {
  list: () =>
    queryOptions({
      queryKey: teamKeys.list(),
      queryFn: () => api.listTeams(),
    }),
  detail: (id: string) =>
    queryOptions({
      queryKey: teamKeys.detail(id),
      queryFn: () => api.getTeam(id),
      enabled: !!id,
    }),
  currentTeam: () =>
    queryOptions({
      queryKey: teamKeys.currentTeam(),
      queryFn: () => api.resolveCurrentTeam(),
    }),
};
