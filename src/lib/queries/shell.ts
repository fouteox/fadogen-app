import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { shellKeys } from "@/lib/query-keys";

export const shellQueries = {
  warnings: () =>
    queryOptions({
      queryKey: shellKeys.warnings(),
      queryFn: () => api.getShellWarnings(),
    }),
};
