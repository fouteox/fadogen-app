import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { phpKeys, composerKeys } from "@/lib/query-keys";

export const phpQueries = {
  versions: () =>
    queryOptions({
      networkMode: "always",
      queryKey: phpKeys.versions(),
      queryFn: () => api.listPhpVersions(),
    }),
  config: (version: string) =>
    queryOptions({
      queryKey: [...phpKeys.all, "config", version] as const,
      queryFn: () => api.getPhpConfig(version),
    }),
};

export const composerQueries = {
  info: () =>
    queryOptions({
      queryKey: composerKeys.info(),
      queryFn: () => api.getComposerInfo(),
    }),
};
