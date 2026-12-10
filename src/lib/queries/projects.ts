import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { projectKeys } from "@/lib/query-keys";

export const projectQueries = {
  list: () =>
    queryOptions({
      queryKey: projectKeys.list(),
      queryFn: () => api.listProjects(),
    }),
  detail: (id: string) =>
    queryOptions({
      queryKey: projectKeys.detail(id),
      queryFn: () => api.getProject(id),
      enabled: id.length > 0,
    }),
  nativeOctane: (id: string) =>
    queryOptions({
      queryKey: projectKeys.nativeOctane(id),
      queryFn: () => api.getNativeOctaneState(id),
    }),
};
