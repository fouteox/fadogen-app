import { useQuery } from "@tanstack/react-query";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import { datastoreQueries } from "@/lib/queries/datastore";

export function usePortValidation(
  port: number | null,
  currentPort: number | null,
  open: boolean,
  excludeServiceId?: string,
) {
  const debouncedPort = useDebouncedValue(port, 300);
  const changed = open && port !== null && port !== currentPort;
  const ready = changed && port === debouncedPort;
  const query = useQuery({
    ...datastoreQueries.portValidation(debouncedPort ?? 0, excludeServiceId),
    enabled: ready,
    staleTime: 0,
  });

  // Never apply the previous port's result while the new input settles.
  const pending = changed && (!ready || query.isFetching || query.isPending);
  const failed = ready && !pending && query.isError;
  const result = ready && !pending && query.isSuccess ? query.data : null;
  return {
    portValidation: result,
    isValidatingPort: pending,
    isPortValid: port !== null && !failed && result?.status !== "in_use_by_service",
    failed,
    retry: query.refetch,
  };
}
