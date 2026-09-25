import type { QueryClient } from "@tanstack/react-query";
import { queryOptions } from "@tanstack/react-query";
import { garageApi, typesenseApi } from "@/lib/api";
import { singletonServiceKeys, type CredentialedService } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";
import type { SharedNativeBuild } from "@/lib/native-builds";
import type { ServiceCredentials } from "@/types";

/** The command that composes each service's block, reached by the same id
 *  that keys everything else of the service. */
const credentialsFetchers: Record<CredentialedService, () => Promise<ServiceCredentials>> = {
  garage: garageApi.getCredentials,
  typesense: typesenseApi.getCredentials,
};

export const singletonServiceQueries = {
  logs: (service: string, queryFn: () => Promise<string[]>) =>
    queryOptions({
      queryKey: singletonServiceKeys.logs(service),
      queryFn,
    }),
  credentials: (service: CredentialedService) =>
    queryOptions({
      queryKey: singletonServiceKeys.credentials(service),
      queryFn: credentialsFetchers[service],
    }),
};

export function singletonServiceLoader(config: {
  queryKey: readonly unknown[];
  getStatus: () => Promise<unknown>;
  nativeBuild?: SharedNativeBuild;
}) {
  return ({ context: { queryClient } }: { context: { queryClient: QueryClient } }) => {
    // Started, not awaited: the probe behind the facts may take seconds, and
    // the page concludes nothing until they arrive.
    if (config.nativeBuild !== undefined)
      void queryClient.prefetchQuery(modeQueries.nativeBuilds());
    return Promise.all([
      queryClient.query({
        queryKey: config.queryKey,
        queryFn: config.getStatus,
        staleTime: "static",
      }),
      queryClient.query({ ...modeQueries.status(), staleTime: "static" }),
    ]);
  };
}
