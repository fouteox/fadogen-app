import { create } from "zustand";
import { getReverbStatus } from "@/lib/api";
import { createSingletonServiceStore, type SingletonServiceStore } from "./singleton-service-store";
import type { ReverbStatusResponse } from "@/types";

export const useReverbStore = create<SingletonServiceStore<ReverbStatusResponse>>()(
  createSingletonServiceStore(getReverbStatus),
);
