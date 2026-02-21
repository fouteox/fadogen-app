import { useQuery } from "@tanstack/react-query";
import { ideQueries } from "@/lib/queries/ide";

export function useInstalledIdes() {
  return useQuery(ideQueries.installed());
}
