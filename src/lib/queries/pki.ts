import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { pkiKeys } from "@/lib/query-keys";

export const pkiQueries = {
  status: () =>
    queryOptions({
      networkMode: "always",
      queryKey: pkiKeys.status(),
      queryFn: () => api.getPkiStatus(),
    }),
};
