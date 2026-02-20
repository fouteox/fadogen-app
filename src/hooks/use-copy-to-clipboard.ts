import { useState, useCallback } from "react";
import { error } from "@tauri-apps/plugin-log";

export function useCopyToClipboard(timeout = 2000) {
  const [hasCopied, setHasCopied] = useState(false);

  const copy = useCallback(
    async (text: string) => {
      try {
        await navigator.clipboard.writeText(text);
        setHasCopied(true);
        setTimeout(() => setHasCopied(false), timeout);
        return true;
      } catch (err) {
        void error(`Failed to copy: ${err}`);
        return false;
      }
    },
    [timeout],
  );

  return { hasCopied, copy };
}
