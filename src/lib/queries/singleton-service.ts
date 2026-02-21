import { queryOptions } from "@tanstack/react-query";
import { singletonServiceKeys } from "@/lib/query-keys";

export const singletonServiceQueries = {
  logs: (service: string, queryFn: () => Promise<string[]>) =>
    queryOptions({
      queryKey: singletonServiceKeys.logs(service),
      queryFn,
    }),
};
