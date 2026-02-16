import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { create } from "zustand";
import {
  listTeams,
  deleteTeam as apiDeleteTeam,
  resolveCurrentTeam,
  selectTeam as apiSelectTeam,
} from "@/lib/api";
import {
  TEAM_BLOB_UPDATED,
  INVITE_JOIN_ACCEPTED,
  type TeamBlobUpdatedPayload,
  type InviteJoinAcceptedPayload,
} from "@/lib/tauri-events";
import { getErrorMessage } from "@/lib/utils";
import type { Team } from "@/types";
import { useCurrentTeamStore } from "./current-team";

// Module-level listener handles (not part of store state)
let blobUpdatedUnlisten: UnlistenFn | null = null;
let joinAcceptedUnlisten: UnlistenFn | null = null;

interface TeamsState {
  teams: Team[];
  currentTeamId: string | null;
  isLoading: boolean;
  error: string | null;

  // Actions
  initialize: () => Promise<void>;
  selectTeam: (teamId: string) => void;
  deleteTeam: (id: string) => Promise<void>;
  refreshTeams: () => Promise<void>;
}

export const useTeamsStore = create<TeamsState>()((set, get) => ({
  teams: [],
  currentTeamId: null,
  isLoading: true,
  error: null,

  initialize: async () => {
    try {
      set({ isLoading: true, error: null });
      const [teams, resolvedTeam] = await Promise.all([listTeams(), resolveCurrentTeam()]);
      const currentTeamId = resolvedTeam?.id ?? null;
      set({ teams, currentTeamId, isLoading: false });

      useCurrentTeamStore.getState().setTeam(resolvedTeam);

      // Listen for P2P blob updates (unlisten previous if re-initialized)
      blobUpdatedUnlisten?.();
      blobUpdatedUnlisten = await listen<TeamBlobUpdatedPayload>(TEAM_BLOB_UPDATED, (event) => {
        void get().refreshTeams();
        const { currentTeamId: current } = get();
        if (current && current === event.payload.teamId) {
          useCurrentTeamStore.getState().loadTeam(current);
        }
      });

      // Listen for invitation acceptances (new team joined)
      joinAcceptedUnlisten?.();
      joinAcceptedUnlisten = await listen<InviteJoinAcceptedPayload>(INVITE_JOIN_ACCEPTED, () => {
        void get().refreshTeams();
      });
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
    void apiSelectTeam(teamId);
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

  refreshTeams: async () => {
    try {
      const teams = await listTeams();
      set({ teams });
    } catch (err) {
      void error(`Failed to refresh teams: ${err}`);
    }
  },
}));
