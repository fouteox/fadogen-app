import { useState, useCallback, useMemo } from "react";
import { MAX_LOG_LINES } from "@/lib/constants";

export function useLiveLogs(initialLogs: string[]) {
  const [liveLogs, setLiveLogs] = useState<string[]>([]);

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
