import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { identityKeys } from "@/lib/query-keys";

export const identityQueries = {
  hasKey: () =>
    queryOptions({
      queryKey: identityKeys.hasKey(),
      queryFn: () => api.hasAgeKey(),
    }),
  publicKey: () =>
    queryOptions({
      queryKey: identityKeys.publicKey(),
      queryFn: () => api.getAgePublicKey(),
    }),
};
