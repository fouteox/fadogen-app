import { queryOptions } from "@tanstack/react-query";
import { type BundleType, getBundleType, getVersion } from "@tauri-apps/api/app";
import { appKeys } from "@/lib/query-keys";

export const appQueries = {
  version: () =>
    queryOptions({
      queryKey: appKeys.version(),
      queryFn: () => getVersion(),
      staleTime: Infinity,
    }),
  /** How the app was installed: `null` outside an installer, in development. */
  bundleType: () =>
    queryOptions({
      queryKey: appKeys.bundleType(),
      queryFn: (): Promise<BundleType | null> => getBundleType(),
      staleTime: Infinity,
    }),
};
