import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import {
  listWatchedDirectories,
  pickAndWatchDirectory,
  removeWatchedDirectory as apiRemoveWatchedDirectory,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { WatchedDirectory } from "@/types";

interface WatchedDirectoriesState {
  directories: WatchedDirectory[];
  isLoading: boolean;
  isOperating: boolean;
  error: string | null;
}

interface WatchedDirectoriesActions {
  initialize: () => Promise<void>;
  add: () => Promise<WatchedDirectory | null>;
  remove: (id: string) => Promise<void>;
  reset: () => void;
}

export const useWatchedDirectoriesStore = create<
  WatchedDirectoriesState & WatchedDirectoriesActions
>()((set) => ({
  directories: [],
  isLoading: true,
  isOperating: false,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const directories = await listWatchedDirectories();
      set({ directories, isLoading: false });
    } catch (err) {
      void error(`Failed to load watched directories: ${err}`);
      set({
        directories: [],
        isLoading: false,
        error: getErrorMessage(
          err,
          i18n.t("Failed to load {{resource}}", {
            resource: i18n.t("watched directories"),
          }),
        ),
      });
    }
  },

  add: async () => {
    try {
      set({ isOperating: true, error: null });
      const newDir = await pickAndWatchDirectory();
      set((state) => {
        const alreadyExists = state.directories.some((d) => d.id === newDir.id);
        return {
          directories: alreadyExists ? state.directories : [...state.directories, newDir],
          isOperating: false,
        };
      });
      return newDir;
    } catch (err) {
      // User cancelled the picker - not an error
      const errorStr = String(err);
      if (errorStr.includes("No folder selected")) {
        set({ isOperating: false });
        return null;
      }
      void error(`Failed to add watched directory: ${err}`);
      set({
        isOperating: false,
        error: getErrorMessage(err, i18n.t("Failed to add directory")),
      });
      return null;
    }
  },

  remove: async (id: string) => {
    try {
      set({ isOperating: true, error: null });
      await apiRemoveWatchedDirectory(id);
      set((state) => ({
        directories: state.directories.filter((d) => d.id !== id),
        isOperating: false,
      }));
    } catch (err) {
      void error(`Failed to remove watched directory: ${err}`);
      set({
        isOperating: false,
        error: getErrorMessage(err, i18n.t("Failed to remove directory")),
      });
      throw err;
    }
  },

  reset: () => {
    set({
      directories: [],
      isLoading: true,
      isOperating: false,
      error: null,
    });
  },
}));
