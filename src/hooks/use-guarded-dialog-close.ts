import { useCallback } from "react";

export function useGuardedDialogClose(isBusy: boolean, onOpenChange: (open: boolean) => void) {
  return useCallback(() => {
    if (!isBusy) onOpenChange(false);
  }, [isBusy, onOpenChange]);
}
