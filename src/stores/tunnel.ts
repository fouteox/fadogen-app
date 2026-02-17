import { create } from "zustand";
import { getAllTunnelStatuses, startQuickTunnel, stopQuickTunnel } from "@/lib/api";
import { createEventListener } from "@/lib/store-events";
import { TUNNEL_STATE } from "@/lib/tauri-events";
import type { TunnelState } from "@/types";

interface TunnelStoreState {
  tunnels: Record<string, TunnelState>;
  isLoading: boolean;

  initialize: () => Promise<void>;
  cleanup: () => void;
  startTunnel: (projectId: string) => Promise<void>;
  stopTunnel: (projectId: string) => Promise<void>;
}

export const useTunnelStore = create<TunnelStoreState>()((set) => {
  const onTunnelState = createEventListener<{ projectId: string; state: TunnelState }>(
    TUNNEL_STATE,
    (event) => {
      set((prev) => ({
        tunnels: {
          ...prev.tunnels,
          [event.payload.projectId]: event.payload.state,
        },
      }));
    },
  );

  return {
    tunnels: {},
    isLoading: true,

    initialize: async () => {
      try {
        set({ isLoading: true });
        const statuses = await getAllTunnelStatuses();
        set({ tunnels: statuses, isLoading: false });

        await onTunnelState.setup();
      } catch {
        set({ tunnels: {}, isLoading: false });
      }
    },

    cleanup: () => {
      onTunnelState.cleanup();
    },

    startTunnel: async (projectId: string) => {
      set((prev) => ({
        tunnels: { ...prev.tunnels, [projectId]: { status: "starting" } },
      }));
      await startQuickTunnel(projectId);
    },

    stopTunnel: async (projectId: string) => {
      set((prev) => ({
        tunnels: { ...prev.tunnels, [projectId]: { status: "stopping" } },
      }));
      await stopQuickTunnel(projectId);
    },
  };
});
