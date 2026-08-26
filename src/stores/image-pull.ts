import { create } from "zustand";
import type { ImagePullProgress } from "@/types";

interface ImagePullState {
  /**
   * Latest progress of every ACTIVE pre-pull batch (mode switch or startup
   * reconciliation, ADR 0015), keyed by batch identity. Batches can
   * overlap — the startup pull runs outside the mode switch lock, a switch
   * can start its own — and each one's completion removes only its own
   * entry: a single displayed slot would go blank for the rest of an
   * overlapping download. Buffered globally (the bridge listens at the app
   * root) so a pull already in flight when the dashboard mounts still
   * shows.
   */
  batches: Record<number, ImagePullProgress>;
  /**
   * Whether the live event stream has spoken at least once (a progress or
   * a completion). Before that, the polled mode status is the source of
   * truth: a pull can start before the app-root listeners mount, and
   * Tauri events are not replayed.
   */
  live: boolean;

  setProgress: (progress: ImagePullProgress) => void;
  /**
   * Forgets one completed batch. Batch 0 is the backend's re-publication
   * sentinel and never matches a live batch.
   */
  clearBatch: (batch: number) => void;
}

export const useImagePullStore = create<ImagePullState>()((set) => ({
  batches: {},
  live: false,

  setProgress: (progress) =>
    set((state) => ({ batches: { ...state.batches, [progress.batch]: progress }, live: true })),

  clearBatch: (batch) =>
    set((state) => {
      if (!(batch in state.batches)) return { live: true };
      const batches = { ...state.batches };
      delete batches[batch];
      return { batches, live: true };
    }),
}));

/**
 * The progress shown to the user: the most recent active batch — batch
 * identities come from a monotonic counter, and numeric keys iterate in
 * ascending order.
 */
export function selectDisplayedProgress(state: ImagePullState): ImagePullProgress | null {
  return Object.values(state.batches).at(-1) ?? null;
}
