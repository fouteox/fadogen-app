import { useState, useCallback, useEffect, useRef } from "react";
import { error } from "@tauri-apps/plugin-log";

export function useCopyToClipboard(timeout = 2000) {
  const [hasCopied, setHasCopied] = useState(false);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Clear any pending reset on unmount to avoid setting state after unmount.
  useEffect(() => {
    return () => {
      if (timerRef.current) clearTimeout(timerRef.current);
    };
  }, []);

  const copy = useCallback(
    async (text: string) => {
      try {
        await navigator.clipboard.writeText(text);
        setHasCopied(true);
        // Reset any in-flight timer so rapid copies don't stack timeouts.
        if (timerRef.current) clearTimeout(timerRef.current);
        timerRef.current = setTimeout(() => {
          setHasCopied(false);
          timerRef.current = null;
        }, timeout);
        return true;
      } catch (err) {
        void error(`Failed to copy: ${err}`);
        return false;
      }
    },
    [timeout],
  );

  const reset = useCallback(() => {
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = null;
    setHasCopied(false);
  }, []);
  return { hasCopied, copy, reset };
}
