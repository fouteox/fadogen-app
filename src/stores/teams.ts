import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import {
  listTeams,
  joinTeam as apiJoinTeam,
  deleteTeam as apiDeleteTeam,
  syncTeam as apiSyncTeam,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Team } from "@/types";
import { useCurrentTeamStore } from "./current-team";

interface TeamsState {
  teams: Team[];
  currentTeamId: string | null;
  isLoading: boolean;
  error: string | null;

  // Actions
  initialize: () => Promise<void>;
  selectTeam: (teamId: string) => void;
  joinTeam: (repoUrl: string) => Promise<Team>;
  deleteTeam: (id: string) => Promise<void>;
  syncTeam: (id: string) => Promise<Team>;
  syncAllTeams: () => Promise<void>;
}

export const useTeamsStore = create<TeamsState>()((set, get) => ({
  teams: [],
  currentTeamId: null,
  isLoading: true,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const teams = await listTeams();
      // Select first team by default
      const currentTeamId = teams.length > 0 ? teams[0].id : null;
      set({ teams, currentTeamId, isLoading: false });

      // Load the selected team's data
      if (currentTeamId) {
        useCurrentTeamStore.getState().loadTeam(currentTeamId);
      }
    } catch (err) {
      void error(`Failed to load teams: ${err}`);
      set({
        teams: [],
        isLoading: false,
        error: getErrorMessage(err, i18n.t("Failed to load {{resource}}", { resource: i18n.t("the teams") })),
      });
    }
  },

  selectTeam: (teamId: string) => {
    set({ currentTeamId: teamId });
    useCurrentTeamStore.getState().loadTeam(teamId);
  },

  joinTeam: async (repoUrl: string) => {
    const newTeam = await apiJoinTeam(repoUrl);
    set((state) => ({
      teams: [...state.teams, newTeam],
    }));
    return newTeam;
  },

  deleteTeam: async (id: string) => {
    await apiDeleteTeam(id);
    const { teams, currentTeamId } = get();
    const newTeams = teams.filter((t) => t.id !== id);
    set({
      teams: newTeams,
      // Select another team if we deleted the current one
      currentTeamId: currentTeamId === id
        ? (newTeams.length > 0 ? newTeams[0].id : null)
        : currentTeamId,
    });
  },

  syncTeam: async (id: string) => {
    const updatedTeam = await apiSyncTeam(id);
    set((state) => ({
      teams: state.teams.map((t) => (t.id === id ? updatedTeam : t)),
    }));
    return updatedTeam;
  },

  syncAllTeams: async () => {
    const { teams } = get();
    // Only sync teams that have a syncUrl
    const syncedTeams = teams.filter((t) => t.syncUrl !== null);
    await Promise.allSettled(syncedTeams.map((t) => get().syncTeam(t.id)));
  },
}));
