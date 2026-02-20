import { create } from "zustand";
import { getTypesenseStatus } from "@/lib/api";
import { createSingletonServiceStore, type SingletonServiceStore } from "./singleton-service-store";
import type { TypesenseStatusResponse } from "@/types";

export const useTypesenseStore = create<SingletonServiceStore<TypesenseStatusResponse>>()(
  createSingletonServiceStore(getTypesenseStatus),
);
