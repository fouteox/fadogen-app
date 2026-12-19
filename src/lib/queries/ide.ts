import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { ideKeys } from "@/lib/query-keys";

export const ideQueries = {
  installed: () =>
    queryOptions({
      networkMode: "always",
      refetchOnMount: "always",
      refetchOnWindowFocus: "always",
      queryKey: ideKeys.installed(),
      queryFn: () => api.detectInstalledIdes(),
    }),
};
