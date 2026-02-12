import { useEffect, useMemo, useRef } from "react";
import { error } from "@tauri-apps/plugin-log";
import { useTeamsStore } from "@/stores/teams";

/**
 * Hook that periodically synchronizes synced teams from their GitHub sources.
 *
 * @param intervalMs - Sync interval in milliseconds (default: 60 seconds)
 * @param enabled - Whether to enable automatic sync (default: true)
 */
export function useTeamSync(intervalMs = 60000, enabled = true) {
  const teams = useTeamsStore((s) => s.teams);
  const syncAllTeams = useTeamsStore((s) => s.syncAllTeams);
  const intervalRef = useRef<number | null>(null);

  // Count teams that have a syncUrl (synced teams)
  const syncedTeamCount = useMemo(
    () => teams.filter((t) => t.syncUrl !== null).length,
    [teams]
  );

  useEffect(() => {
    // Don't start polling if disabled or no synced teams
    if (!enabled || syncedTeamCount === 0) {
      if (intervalRef.current !== null) {
        window.clearInterval(intervalRef.current);
        intervalRef.current = null;
      }
      return;
    }

    // Start polling
    intervalRef.current = window.setInterval(() => {
      syncAllTeams().catch((err) => {
        void error(`[TeamSync] Failed to sync teams: ${err}`);
      });
    }, intervalMs);

    // Cleanup on unmount or when dependencies change
    return () => {
      if (intervalRef.current !== null) {
        window.clearInterval(intervalRef.current);
        intervalRef.current = null;
      }
    };
  }, [syncedTeamCount, syncAllTeams, intervalMs, enabled]);
}
