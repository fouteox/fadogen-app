import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { ideKeys } from "@/lib/query-keys";

export const ideQueries = {
  installed: () =>
    queryOptions({
      queryKey: ideKeys.installed(),
      queryFn: () => api.detectInstalledIdes(),
    }),
};
