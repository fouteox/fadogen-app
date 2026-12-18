import { useState, useCallback, useEffect, useRef } from "react";
import { error } from "@tauri-apps/plugin-log";

export function useCopyToClipboard(timeout = 2000) {
  const [hasCopied, setHasCopied] = useState(false);
  const generation = useRef(0);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  // Clear any pending reset on unmount to avoid setting state after unmount.
  useEffect(() => {
    return () => {
      generation.current++;
      if (timerRef.current) clearTimeout(timerRef.current);
    };
  }, []);

  const copy = useCallback(
    async (text: string) => {
      const current = generation.current;
      try {
        await navigator.clipboard.writeText(text);
        // The text may have changed while the clipboard was waiting for permission.
        if (generation.current !== current) return true;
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
    generation.current++;
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = null;
    setHasCopied(false);
  }, []);
  return { hasCopied, copy, reset };
}
