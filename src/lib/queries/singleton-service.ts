import type { QueryClient } from "@tanstack/react-query";
import { queryOptions } from "@tanstack/react-query";
import { singletonServiceKeys } from "@/lib/query-keys";
import { modeQueries } from "@/lib/queries/mode";

export const singletonServiceQueries = {
  logs: (service: string, queryFn: () => Promise<string[]>) =>
    queryOptions({
      queryKey: singletonServiceKeys.logs(service),
      queryFn,
    }),
};

export function singletonServiceLoader(config: {
  queryKey: readonly unknown[];
  getStatus: () => Promise<unknown>;
}) {
  return ({ context: { queryClient } }: { context: { queryClient: QueryClient } }) =>
    Promise.all([
      queryClient.query({
        queryKey: config.queryKey,
        queryFn: config.getStatus,
        staleTime: "static",
      }),
      queryClient.query({ ...modeQueries.status(), staleTime: "static" }),
    ]);
}
