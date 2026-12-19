import { create } from "zustand";

import type { InstallPhase } from "@/bindings";
import type { DownloadProgress } from "@/types";

interface ServiceOpsState {
  operatingServices: Set<string>;
  downloadProgress: Record<string, DownloadProgress>;
  installPhases: Record<string, InstallPhase>;
  serviceErrors: Record<string, string>;
  projectGenerating: boolean;

  addOperating: (id: string) => void;
  removeOperating: (id: string) => void;
  setDownloadProgress: (id: string, progress: DownloadProgress) => void;
  clearDownloadProgress: (id: string) => void;
  setInstallPhase: (id: string, phase: InstallPhase) => void;
  clearInstallPhase: (id: string) => void;
  setServiceError: (id: string, error: string) => void;
  clearServiceError: (id: string) => void;
  setProjectGenerating: (generating: boolean) => void;
}

export const useServiceOpsStore = create<ServiceOpsState>()((set) => ({
  operatingServices: new Set<string>(),
  downloadProgress: {},
  installPhases: {},
  serviceErrors: {},
  projectGenerating: false,

  addOperating: (id) =>
    set((s) => {
      const operatingServices = new Set(s.operatingServices);
      operatingServices.add(id);
      return { operatingServices };
    }),

  removeOperating: (id) =>
    set((s) => {
      const operatingServices = new Set(s.operatingServices);
      operatingServices.delete(id);
      return { operatingServices };
    }),

  setDownloadProgress: (id, progress) =>
    set((s) => ({
      downloadProgress: { ...s.downloadProgress, [id]: progress },
    })),

  clearDownloadProgress: (id) =>
    set((s) => {
      const { [id]: _, ...rest } = s.downloadProgress;
      return { downloadProgress: rest };
    }),

  setInstallPhase: (id, phase) =>
    set((s) => ({
      installPhases: { ...s.installPhases, [id]: phase },
    })),

  clearInstallPhase: (id) =>
    set((s) => {
      const { [id]: _, ...rest } = s.installPhases;
      return { installPhases: rest };
    }),

  setServiceError: (id, error) =>
    set((s) => ({
      serviceErrors: { ...s.serviceErrors, [id]: error },
    })),

  clearServiceError: (id) =>
    set((s) => {
      const { [id]: _, ...rest } = s.serviceErrors;
      return { serviceErrors: rest };
    }),

  setProjectGenerating: (generating) => set({ projectGenerating: generating }),
}));
