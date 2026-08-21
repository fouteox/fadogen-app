import { useEffect, useState } from "react";
import { events } from "@/bindings";

const MAX_LOG_LINES = 1000;

interface ProvisioningStream {
  progress: string;
  logs: string[];
  /** Clears the buffered progress and logs (e.g. before re-running an action). */
  reset: () => void;
}

/**
 * Subscribes to the provisioning progress + log streams for a single server
 * while `active` is true, buffering the last {@link MAX_LOG_LINES} log lines.
 * Shared by the provision and DNS-configuration dialogs, which stream the same
 * backend events.
 */
export function useProvisioningStream(serverId: string, active: boolean): ProvisioningStream {
  const [progress, setProgress] = useState("");
  const [logs, setLogs] = useState<string[]>([]);

  useEffect(() => {
    if (!active) return;

    const unlistenProgress = events.provisioningProgress.listen((event) => {
      if (event.payload.serverId === serverId) {
        setProgress(event.payload.progress);
      }
    });
    const unlistenLog = events.provisioningLog.listen((event) => {
      if (event.payload.serverId === serverId) {
        setLogs((prev) => [...prev, event.payload.line].slice(-MAX_LOG_LINES));
      }
    });

    return () => {
      void unlistenProgress.then((fn) => fn());
      void unlistenLog.then((fn) => fn());
    };
  }, [active, serverId]);

  const reset = () => {
    setProgress("");
    setLogs([]);
  };

  return { progress, logs, reset };
}
