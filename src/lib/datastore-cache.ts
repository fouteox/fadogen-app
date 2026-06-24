import type { QueryClient } from "@tanstack/react-query";
import { datastoreKeys } from "@/lib/query-keys";
import type { ServiceVersionInfo } from "@/types";

/**
 * Patches a single service, matched by id, inside both the databases and caches
 * query caches. Used for optimistic updates and for applying transient-status
 * events directly without a refetch (the service may not be in the DB yet during
 * an install, or may be Stopped during an update).
 */
export function patchServiceInDatastoreCache(
  queryClient: QueryClient,
  id: string,
  updater: (s: ServiceVersionInfo) => ServiceVersionInfo,
) {
  for (const key of [datastoreKeys.databases(), datastoreKeys.caches()]) {
    queryClient.setQueryData<ServiceVersionInfo[]>(key, (old) =>
      old?.map((s) => (s.id === id ? updater(s) : s)),
    );
  }
}
