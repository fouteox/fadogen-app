import { create } from "zustand";

export interface DownloadProgress {
  bytesDownloaded: number;
  totalBytes: number;
  percentage: number;
  version?: string;
}

interface ServiceOpsState {
  operatingServices: Set<string>;
  downloadProgress: Record<string, DownloadProgress>;
  serviceErrors: Record<string, string>;

  addOperating: (id: string) => void;
  removeOperating: (id: string) => void;
  setDownloadProgress: (id: string, progress: DownloadProgress) => void;
  clearDownloadProgress: (id: string) => void;
  setServiceError: (id: string, error: string) => void;
  clearServiceError: (id: string) => void;
}

export const useServiceOpsStore = create<ServiceOpsState>()((set) => ({
  operatingServices: new Set<string>(),
  downloadProgress: {},
  serviceErrors: {},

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

  setServiceError: (id, error) =>
    set((s) => ({
      serviceErrors: { ...s.serviceErrors, [id]: error },
    })),

  clearServiceError: (id) =>
    set((s) => {
      const { [id]: _, ...rest } = s.serviceErrors;
      return { serviceErrors: rest };
    }),
}));
