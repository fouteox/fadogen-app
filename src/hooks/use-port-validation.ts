import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useDebouncedValue } from "@/hooks/use-debounced-value";
import { datastoreQueries } from "@/lib/queries/datastore";
import { datastoreKeys } from "@/lib/query-keys";
import type { PortValidation } from "@/types";

interface UsePortValidationResult {
  portValidation: PortValidation | null;
  isValidatingPort: boolean;
  isPortValid: boolean;
  resetValidation: () => void;
}

/**
 * Validates a port number with debounce.
 * Skips validation when the port matches `currentPort` (unchanged).
 */
export function usePortValidation(
  port: number,
  currentPort: number | null,
  excludeServiceId?: string,
): UsePortValidationResult {
  const queryClient = useQueryClient();
  const debouncedPort = useDebouncedValue(port, 300);
  const shouldValidate = !!debouncedPort && debouncedPort !== currentPort;

  const { data: portValidation = null, isFetching: isValidatingPort } = useQuery({
    ...datastoreQueries.portValidation(debouncedPort, excludeServiceId),
    enabled: shouldValidate,
  });

  const validationResult = shouldValidate ? portValidation : null;
  const isPortValid = !validationResult || validationResult.status !== "in_use_by_service";

  const resetValidation = () => {
    queryClient.removeQueries({
      queryKey: datastoreKeys.portValidation(debouncedPort, excludeServiceId),
    });
  };

  return { portValidation: validationResult, isValidatingPort, isPortValid, resetValidation };
}
