import { create } from "zustand";
import type { ImagePullProgress } from "@/types";

interface ImagePullState {
  /**
   * The pinned image currently being pre-pulled (mode switch or startup
   * reconciliation, ADR 0015), or null outside a batch. Buffered globally —
   * the bridge listens at the app root — so a pull already in flight when
   * the dashboard mounts still shows its progress.
   */
  progress: ImagePullProgress | null;

  setProgress: (progress: ImagePullProgress) => void;
  /**
   * Clears the display only when the closed batch is the displayed one:
   * two batches can overlap (the startup pull runs outside the mode switch
   * lock, a switch can start its own), and the completion of one must not
   * clear the other's progress. Batch 0 is the backend's re-publication
   * sentinel and never matches a live batch.
   */
  clearBatch: (batch: number) => void;
}

export const useImagePullStore = create<ImagePullState>()((set) => ({
  progress: null,

  setProgress: (progress) => set({ progress }),

  clearBatch: (batch) =>
    set((state) => (state.progress?.batch === batch ? { progress: null } : state)),
}));
