import { queryOptions } from "@tanstack/react-query";
import { isEnabled } from "@tauri-apps/plugin-autostart";
import { autostartKeys } from "@/lib/query-keys";

export const autostartQueries = {
  isEnabled: () =>
    queryOptions({
      queryKey: autostartKeys.isEnabled(),
      queryFn: () => isEnabled(),
    }),
};
