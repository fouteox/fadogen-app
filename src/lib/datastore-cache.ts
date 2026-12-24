import type { QueryClient } from "@tanstack/react-query";
import { datastoreKeys } from "@/lib/query-keys";
import type { ServiceVersionInfo } from "@/types";

/**
 * Patches a single service, matched by id, inside both the databases and caches
 * query caches, for the optimistic updates.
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
