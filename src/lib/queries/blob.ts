import { queryOptions } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { blobKeys } from "@/lib/query-keys";

export const blobQueries = {
  hasBlob: () =>
    queryOptions({
      networkMode: "always",
      queryKey: blobKeys.hasBlob(),
      queryFn: () => api.hasUserBlob(),
    }),
  userBlob: () =>
    queryOptions({
      queryKey: blobKeys.userBlob(),
      queryFn: () => api.getUserBlob(),
    }),
};
