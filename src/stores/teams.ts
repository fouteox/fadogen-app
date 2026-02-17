import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import {
  listTeams,
  deleteTeam as apiDeleteTeam,
  resolveCurrentTeam,
  selectTeam as apiSelectTeam,
} from "@/lib/api";
import { createEventListener } from "@/lib/store-events";
import {
  TEAM_BLOB_UPDATED,
  INVITE_JOIN_ACCEPTED,
  TEAM_EVICTED,
  PERSONAL_BLOB_UPDATED,
  type TeamBlobUpdatedPayload,
  type InviteJoinAcceptedPayload,
  type TeamEvictedPayload,
} from "@/lib/tauri-events";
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
  cleanup: () => void;
  selectTeam: (teamId: string) => void;
  deleteTeam: (id: string) => Promise<void>;
  refreshTeams: () => Promise<void>;
}

/** Removes a team from the local store and updates currentTeamId if needed. */
function removeTeamFromStore(
  get: () => TeamsState,
  set: (partial: Partial<TeamsState>) => void,
  teamId: string,
) {
  const { teams, currentTeamId } = get();
  const newTeams = teams.filter((t) => t.id !== teamId);
  const newCurrentId =
    currentTeamId === teamId ? (newTeams[0]?.id ?? null) : currentTeamId;
  set({ teams: newTeams, currentTeamId: newCurrentId });
  if (newCurrentId) {
    useCurrentTeamStore.getState().loadTeam(newCurrentId);
  } else {
    useCurrentTeamStore.getState().clear();
  }
}

export const useTeamsStore = create<TeamsState>()((set, get) => {
  const onBlobUpdated = createEventListener<TeamBlobUpdatedPayload>(
    TEAM_BLOB_UPDATED,
    (event) => {
      void get().refreshTeams();
      const { currentTeamId: current } = get();
      if (current && current === event.payload.teamId) {
        useCurrentTeamStore.getState().loadTeam(current);
      }
    },
  );

  const onJoinAccepted = createEventListener<InviteJoinAcceptedPayload>(
    INVITE_JOIN_ACCEPTED,
    () => {
      void get().refreshTeams();
    },
  );

  const onEvicted = createEventListener<TeamEvictedPayload>(
    TEAM_EVICTED,
    (event) => {
      removeTeamFromStore(get, set, event.payload.teamId);
    },
  );

  const onPersonalBlobUpdated = createEventListener<void>(
    PERSONAL_BLOB_UPDATED,
    () => {
      void get().refreshTeams();
    },
  );

  return {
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

        await onBlobUpdated.setup();
        await onJoinAccepted.setup();
        await onEvicted.setup();
        await onPersonalBlobUpdated.setup();
      } catch (err) {
        void error(`Failed to load teams: ${err}`);
        set({
          teams: [],
          isLoading: false,
          error: getErrorMessage(err, i18n.t("Failed to load {{resource}}", { resource: i18n.t("the teams") })),
        });
      }
    },

    cleanup: () => {
      onBlobUpdated.cleanup();
      onJoinAccepted.cleanup();
      onEvicted.cleanup();
      onPersonalBlobUpdated.cleanup();
    },

    selectTeam: (teamId: string) => {
      set({ currentTeamId: teamId });
      useCurrentTeamStore.getState().loadTeam(teamId);
      void apiSelectTeam(teamId);
    },

    deleteTeam: async (id: string) => {
      await apiDeleteTeam(id);
      removeTeamFromStore(get, set, id);
    },

    refreshTeams: async () => {
      try {
        const teams = await listTeams();
        set({ teams });
      } catch (err) {
        void error(`Failed to refresh teams: ${err}`);
      }
    },
  };
});
