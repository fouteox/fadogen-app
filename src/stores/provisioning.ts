import { create } from "zustand";

const MAX_LOG_LINES = 1000;

/** Stable empty array so selecting a not-yet-seen server's logs keeps a constant
 *  reference (avoids re-render loops with `useSyncExternalStore`). */
const EMPTY_LOGS: readonly string[] = [];

interface ProvisioningState {
  /** Buffered log lines per server id. */
  logs: Record<string, string[]>;
  /** Latest progress line per server id. */
  progress: Record<string, string>;
  /**
   * Server ids whose provisioning this client has kicked off. Gates the
   * dedicated page's auto-start against React StrictMode double-invokes and
   * page remounts (navigating away and back while a run is in flight).
   */
  started: Set<string>;

  appendLog: (serverId: string, line: string) => void;
  setProgress: (serverId: string, progress: string) => void;
  /** Clears buffered logs and progress for a server (before a fresh run). */
  clear: (serverId: string) => void;
  markStarted: (serverId: string) => void;
  clearStarted: (serverId: string) => void;
}

export const useProvisioningStore = create<ProvisioningState>()((set) => ({
  logs: {},
  progress: {},
  started: new Set<string>(),

  appendLog: (serverId, line) =>
    set((s) => {
      const next = [...(s.logs[serverId] ?? []), line].slice(-MAX_LOG_LINES);
      return { logs: { ...s.logs, [serverId]: next } };
    }),

  setProgress: (serverId, progress) =>
    set((s) => ({ progress: { ...s.progress, [serverId]: progress } })),

  clear: (serverId) =>
    set((s) => {
      const { [serverId]: _logs, ...logs } = s.logs;
      const { [serverId]: _progress, ...progress } = s.progress;
      return { logs, progress };
    }),

  markStarted: (serverId) =>
    set((s) => {
      if (s.started.has(serverId)) return s;
      const started = new Set(s.started);
      started.add(serverId);
      return { started };
    }),

  clearStarted: (serverId) =>
    set((s) => {
      if (!s.started.has(serverId)) return s;
      const started = new Set(s.started);
      started.delete(serverId);
      return { started };
    }),
}));

/** Subscribes to a single server's buffered log lines. */
export function useProvisioningLogs(serverId: string): string[] {
  return useProvisioningStore((s) => s.logs[serverId] ?? (EMPTY_LOGS as string[]));
}

/** Subscribes to a single server's latest progress line. */
export function useProvisioningProgress(serverId: string): string {
  return useProvisioningStore((s) => s.progress[serverId] ?? "");
}

/** Whether this client has already kicked off provisioning for a server. */
export function useProvisioningStarted(serverId: string): boolean {
  return useProvisioningStore((s) => s.started.has(serverId));
}
