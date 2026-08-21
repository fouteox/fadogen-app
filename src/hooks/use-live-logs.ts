import { useState, useCallback, useMemo } from "react";
import { MAX_LOG_LINES } from "@/lib/constants";

export function useLiveLogs(initialLogs: string[]) {
  const [liveLogs, setLiveLogs] = useState<string[]>([]);

  // A fresh snapshot already contains everything buffered so far, including the
  // lines we appended live since the last snapshot. Drop the live buffer the
  // moment a new snapshot arrives so those lines aren't rendered twice; events
  // that arrive afterwards append on top of the new baseline. Resetting during
  // render (not in an effect) avoids a frame that shows the duplicates.
  const [snapshot, setSnapshot] = useState(initialLogs);
  if (snapshot !== initialLogs) {
    setSnapshot(initialLogs);
    setLiveLogs([]);
  }

  const logs = useMemo(
    () => [...initialLogs, ...liveLogs].slice(-MAX_LOG_LINES),
    [initialLogs, liveLogs],
  );

  const addLog = useCallback((line: string) => {
    setLiveLogs((prev) => [...prev, line].slice(-MAX_LOG_LINES));
  }, []);

  const clearLogs = useCallback(() => setLiveLogs([]), []);

  return { logs, addLog, clearLogs };
}
