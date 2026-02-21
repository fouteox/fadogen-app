import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { settingsKeys } from "@/lib/query-keys";

export const settingsQueries = {
  get: () =>
    queryOptions({
      queryKey: settingsKeys.all,
      queryFn: () => api.getSettings(),
    }),
};
