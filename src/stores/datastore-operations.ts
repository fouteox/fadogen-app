import { create } from "zustand";
import type { ServiceDownloadProgress } from "@/types";

interface DatastoreOpsState {
  operatingServices: Set<string>;
  downloadProgress: ServiceDownloadProgress | null;
  serviceErrors: Record<string, string>;

  addOperating: (id: string) => void;
  removeOperating: (id: string) => void;
  setServiceError: (id: string, error: string) => void;
  clearServiceError: (id: string) => void;
}

export const useDatastoreOpsStore = create<DatastoreOpsState>()((set) => ({
  operatingServices: new Set<string>(),
  downloadProgress: null,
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
