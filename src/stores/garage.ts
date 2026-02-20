import { create } from "zustand";
import { getGarageStatus } from "@/lib/api";
import { createSingletonServiceStore, type SingletonServiceStore } from "./singleton-service-store";
import type { GarageStatusResponse } from "@/types";

export const useGarageStore = create<SingletonServiceStore<GarageStatusResponse>>()(
  createSingletonServiceStore(getGarageStatus),
);
