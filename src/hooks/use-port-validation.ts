import { useState, useEffect } from "react";
import { validateServicePort } from "@/lib/api";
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
  const [portValidation, setPortValidation] = useState<PortValidation | null>(null);
  const [isValidatingPort, setIsValidatingPort] = useState(false);

  useEffect(() => {
    if (!port || port === currentPort) {
      setPortValidation(null);
      return;
    }
    setIsValidatingPort(true);
    const timer = setTimeout(async () => {
      try {
        const validation = await validateServicePort(port, excludeServiceId);
        setPortValidation(validation);
      } finally {
        setIsValidatingPort(false);
      }
    }, 300);
    return () => clearTimeout(timer);
  }, [port, currentPort, excludeServiceId]);

  const isPortValid = !portValidation || portValidation.status !== "in_use_by_service";

  const resetValidation = () => setPortValidation(null);

  return { portValidation, isValidatingPort, isPortValid, resetValidation };
}
