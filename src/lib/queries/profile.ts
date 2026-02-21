import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { profileKeys } from "@/lib/query-keys";

export const profileQueries = {
  githubConnected: () =>
    queryOptions({
      queryKey: profileKeys.githubConnected(),
      queryFn: () => api.hasGitHubToken(),
    }),
};
