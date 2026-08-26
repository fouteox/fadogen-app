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

  setProgress: (progress: ImagePullProgress | null) => void;
}

export const useImagePullStore = create<ImagePullState>()((set) => ({
  progress: null,

  setProgress: (progress) => set({ progress }),
}));
