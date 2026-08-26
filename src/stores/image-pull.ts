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
   * Identities of the batches whose completion the store processed, most
   * recent last (bounded). The polled mode status can lag behind the
   * event stream: a stale response still carrying a batch the store saw
   * complete must not resurrect its display.
   */
  closed: number[];

  setProgress: (progress: ImagePullProgress) => void;
  /**
   * Forgets one completed batch. Batch 0 is the backend's re-publication
   * sentinel and never matches a live batch.
   */
  clearBatch: (batch: number) => void;
}

export const useImagePullStore = create<ImagePullState>()((set) => ({
  batches: {},
  closed: [],

  setProgress: (progress) =>
    set((state) => ({ batches: { ...state.batches, [progress.batch]: progress } })),

  clearBatch: (batch) =>
    set((state) => {
      const batches = { ...state.batches };
      delete batches[batch];
      const closed = [...state.closed.filter((b) => b !== batch), batch].slice(-8);
      return { batches, closed };
    }),
}));

/**
 * The progress shown to the user: the most recent active batch — batch
 * identities come from a monotonic counter, and numeric keys iterate in
 * ascending order.
 */
export function selectDisplayedProgress(
  state: Pick<ImagePullState, "batches">,
): ImagePullProgress | null {
  return Object.values(state.batches).at(-1) ?? null;
}

/**
 * Merges the event-backed store with the batch the polled mode status
 * reports: a pull can start before the app-root listeners mount (Tauri
 * events are not replayed), and only the backend mirror knows that batch —
 * but a batch the store saw complete is never resurrected by a stale poll.
 * The newest batch wins: identities come from a monotonic counter.
 */
export function mergeDisplayedProgress(
  state: Pick<ImagePullState, "batches" | "closed">,
  backend: ImagePullProgress | null,
): ImagePullProgress | null {
  const fromStore = selectDisplayedProgress(state);
  const candidate = backend && !state.closed.includes(backend.batch) ? backend : null;
  if (!fromStore) return candidate;
  if (!candidate) return fromStore;
  return candidate.batch > fromStore.batch ? candidate : fromStore;
}
