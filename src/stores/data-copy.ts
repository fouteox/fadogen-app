import { create } from "zustand";
import type { DataCopyPhase } from "@/types";

interface DataCopyState {
  /**
   * The phase each project's data copy is in right now (ADR 0025), keyed
   * by project. A logical dump does not announce its size, so the backend
   * names what it is doing instead of counting bytes. Buffered globally
   * (the bridge listens at the app root), and the backend closes every
   * copy — on failure too — so the store never keeps a stale entry.
   */
  phases: Record<string, DataCopyPhase>;

  setPhase: (projectId: string, phase: DataCopyPhase) => void;
  clearProject: (projectId: string) => void;
}

export const useDataCopyStore = create<DataCopyState>()((set) => ({
  phases: {},

  setPhase: (projectId, phase) =>
    set((state) => ({ phases: { ...state.phases, [projectId]: phase } })),

  clearProject: (projectId) =>
    set((state) => {
      const phases = { ...state.phases };
      delete phases[projectId];
      return { phases };
    }),
}));
