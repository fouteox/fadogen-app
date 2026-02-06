import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { create } from "zustand";
import { getAllTunnelStatuses, startQuickTunnel, stopQuickTunnel } from "@/lib/api";
import type { TunnelState } from "@/types";

let unlistenTunnelState: UnlistenFn | null = null;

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

      if (!unlistenTunnelState) {
        unlistenTunnelState = await listen<{ projectId: string; state: TunnelState }>(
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
      }
    } catch {
      set({ tunnels: {}, isLoading: false });
    }
  },

  cleanup: () => {
    if (unlistenTunnelState) {
      unlistenTunnelState();
      unlistenTunnelState = null;
    }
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
