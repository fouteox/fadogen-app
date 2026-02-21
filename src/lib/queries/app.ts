import { queryOptions } from "@tanstack/react-query";
import { getVersion } from "@tauri-apps/api/app";
import { appKeys } from "@/lib/query-keys";

export const appQueries = {
  version: () =>
    queryOptions({
      queryKey: appKeys.version(),
      queryFn: () => getVersion(),
      staleTime: Infinity,
    }),
};
