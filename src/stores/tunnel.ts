import { create } from "zustand";
import { getAllTunnelStatuses, startQuickTunnel, stopQuickTunnel } from "@/lib/api";
import { setupStoreEventListener, cleanupStoreEventListener } from "@/lib/store-events";
import type { TunnelState } from "@/types";

interface TunnelStoreState {
  tunnels: Record<string, TunnelState>;
  isLoading: boolean;

  initialize: () => Promise<void>;
  cleanup: () => void;
  startTunnel: (projectId: string) => Promise<void>;
  stopTunnel: (projectId: string) => Promise<void>;
}

export const useTunnelStore = create<TunnelStoreState>()((set) => ({
  tunnels: {},
  isLoading: true,

  initialize: async () => {
    try {
      set({ isLoading: true });
      const statuses = await getAllTunnelStatuses();
      set({ tunnels: statuses, isLoading: false });

      await setupStoreEventListener<{ projectId: string; state: TunnelState }>(
        "tunnel:state",
        "tunnel:state",
        (event) => {
          set((prev) => ({
            tunnels: {
              ...prev.tunnels,
              [event.payload.projectId]: event.payload.state,
            },
          }));
        }
      );
    } catch {
      set({ tunnels: {}, isLoading: false });
    }
  },

  cleanup: () => {
    cleanupStoreEventListener("tunnel:state");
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
}));
