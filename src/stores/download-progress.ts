import { create } from "zustand";
import type { DownloadProgress, ComposerDownloadProgress, BunDownloadProgress } from "@/types";

interface DownloadProgressState {
  // PHP + Composer (shared operating flag)
  phpOperating: boolean;
  phpDownloadProgress: DownloadProgress | null;
  composerDownloadProgress: ComposerDownloadProgress | null;
  setPhpOperating: (v: boolean) => void;

  // Node + Bun (shared operating flag)
  jsOperating: boolean;
  nodeDownloadProgress: DownloadProgress | null;
  bunDownloadProgress: BunDownloadProgress | null;
  setJsOperating: (v: boolean) => void;
}

export const useDownloadProgressStore = create<DownloadProgressState>()((set) => ({
  phpOperating: false,
  phpDownloadProgress: null,
  composerDownloadProgress: null,
  setPhpOperating: (v) => set({ phpOperating: v }),

  jsOperating: false,
  nodeDownloadProgress: null,
  bunDownloadProgress: null,
  setJsOperating: (v) => set({ jsOperating: v }),
}));
