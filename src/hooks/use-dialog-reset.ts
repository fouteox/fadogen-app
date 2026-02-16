import { useEffect, useRef } from "react";

export function useDialogReset(open: boolean, resetFn: () => void) {
  const resetRef = useRef(resetFn);
  resetRef.current = resetFn;

  useEffect(() => {
    if (open) resetRef.current();
  }, [open]);
}
