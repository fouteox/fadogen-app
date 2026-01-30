import i18n from "i18next";
import { create } from "zustand";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { listProjects, deleteProject as apiDeleteProject } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Project } from "@/types";

interface ProjectsState {
  projects: Project[];
  isLoading: boolean;
  error: string | null;
}

interface ProjectsActions {
  initialize: () => Promise<void>;
  deleteProject: (id: string) => Promise<void>;
  reset: () => void;
}

let unlistenCreated: UnlistenFn | null = null;
let unlistenDeleted: UnlistenFn | null = null;

export const useProjectsStore = create<ProjectsState & ProjectsActions>()(
  (set) => ({
    projects: [],
    isLoading: true,
    error: null,

    initialize: async () => {
      // Cleanup previous listeners to prevent memory leaks
      unlistenCreated?.();
      unlistenDeleted?.();
      unlistenCreated = null;
      unlistenDeleted = null;

      try {
        set({ isLoading: true, error: null });
        const projects = await listProjects();
        set({ projects, isLoading: false });

        // Listen for project-created events from watcher
        unlistenCreated = await listen<Project>("project-created", (event) => {
          set((state) => {
            // Avoid duplicates
            if (state.projects.some((p) => p.id === event.payload.id)) {
              return state;
            }
            return { projects: [...state.projects, event.payload] };
          });
        });

        // Listen for project-deleted events from watcher
        unlistenDeleted = await listen<string>("project-deleted", (event) => {
          set((state) => ({
            projects: state.projects.filter((p) => p.id !== event.payload),
          }));
        });
      } catch (error) {
        console.error("Failed to load projects:", error);
        set({
          projects: [],
          isLoading: false,
          error: getErrorMessage(
            error,
            i18n.t("Failed to load {{resource}}", {
              resource: i18n.t("projects"),
            })
          ),
        });
      }
    },

    deleteProject: async (id: string) => {
      await apiDeleteProject(id);
      set((state) => ({
        projects: state.projects.filter((p) => p.id !== id),
      }));
    },

    reset: () => {
      unlistenCreated?.();
      unlistenDeleted?.();
      unlistenCreated = null;
      unlistenDeleted = null;
      set({
        projects: [],
        isLoading: true,
        error: null,
      });
    },
  })
);
