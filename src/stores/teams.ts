import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import {
  listTeams,
  getTeam,
  deleteTeam as apiDeleteTeam,
  resolveCurrentTeam,
  selectTeam as apiSelectTeam,
  removeMember as removeMemberApi,
  updateMemberRole as updateMemberRoleApi,
  updateMember as updateMemberApi,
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
import type { Team, TeamRole } from "@/types";

interface TeamsState {
  teams: Team[];
  currentTeamId: string | null;
  isLoading: boolean;
  isBusy: boolean;
  error: string | null;

  initialize: () => Promise<void>;
  cleanup: () => void;
  selectTeam: (teamId: string) => void;
  deleteTeam: (id: string) => Promise<void>;
  refreshTeams: () => Promise<void>;
  loadCurrentTeam: (teamId: string) => Promise<void>;
  clearCurrentTeam: () => void;
  removeMember: (publicKey: string) => Promise<void>;
  updateMemberRole: (publicKey: string, role: TeamRole) => Promise<void>;
  updateMember: (
    currentPublicKey: string,
    newPublicKey: string,
    name: string,
    role: TeamRole,
  ) => Promise<void>;
}

function upsertTeam(teams: Team[], team: Team): Team[] {
  const exists = teams.some((t) => t.id === team.id);
  if (!exists) return [...teams, team];
  return teams.map((t) => (t.id === team.id ? team : t));
}

export const useTeamsStore = create<TeamsState>()((set, get) => {
  const withTeamAction = async (action: (team: Team) => Promise<unknown>) => {
    const { currentTeamId, teams } = get();
    const team = teams.find((t) => t.id === currentTeamId);
    if (!team) {
      throw new Error("No team loaded");
    }

    try {
      set({ isBusy: true, error: null });
      await action(team);
      const updatedTeam = await getTeam(team.id);
      set({
        teams: upsertTeam(get().teams, updatedTeam),
        isBusy: false,
      });
    } catch (err) {
      set({ isBusy: false });
      throw err;
    }
  };

  const removeTeamFromStore = (teamId: string) => {
    const { teams, currentTeamId } = get();
    const newTeams = teams.filter((t) => t.id !== teamId);
    const newCurrentId =
      currentTeamId === teamId ? (newTeams[0]?.id ?? null) : currentTeamId;
    set({ teams: newTeams, currentTeamId: newCurrentId });
  };

  const onBlobUpdated = createEventListener<TeamBlobUpdatedPayload>(
    TEAM_BLOB_UPDATED,
    (event) => {
      void get().refreshTeams();
      const { currentTeamId } = get();
      if (currentTeamId === event.payload.teamId) {
        void get().loadCurrentTeam(currentTeamId);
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
      removeTeamFromStore(event.payload.teamId);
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
    isBusy: false,
    error: null,

    initialize: async () => {
      try {
        set({ isLoading: true, error: null });
        const [teams, resolvedTeam] = await Promise.all([listTeams(), resolveCurrentTeam()]);
        const currentTeamId = resolvedTeam?.id ?? null;
        set({
          teams: resolvedTeam ? upsertTeam(teams, resolvedTeam) : teams,
          currentTeamId,
          isLoading: false,
        });

        await Promise.all([
          onBlobUpdated.setup(),
          onJoinAccepted.setup(),
          onEvicted.setup(),
          onPersonalBlobUpdated.setup(),
        ]);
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
      void get().loadCurrentTeam(teamId);
      void apiSelectTeam(teamId);
    },

    deleteTeam: async (id: string) => {
      await apiDeleteTeam(id);
      removeTeamFromStore(id);
    },

    refreshTeams: async () => {
      try {
        const teams = await listTeams();
        set({ teams });
      } catch (err) {
        void error(`Failed to refresh teams: ${err}`);
      }
    },

    loadCurrentTeam: async (teamId: string) => {
      try {
        set({ isBusy: true, error: null, currentTeamId: teamId });
        const team = await getTeam(teamId);
        set({
          teams: upsertTeam(get().teams, team),
          isBusy: false,
        });
      } catch (err) {
        void error(`Failed to load team: ${err}`);
        set({
          isBusy: false,
          error: getErrorMessage(err, i18n.t("Failed to load the team")),
        });
      }
    },

    clearCurrentTeam: () => {
      set({ currentTeamId: null, error: null });
    },

    removeMember: (publicKey) =>
      withTeamAction((team) => removeMemberApi(team.id, publicKey)),

    updateMemberRole: (publicKey, role) =>
      withTeamAction((team) => updateMemberRoleApi(team.id, publicKey, role)),

    updateMember: (currentPublicKey, newPublicKey, name, role) =>
      withTeamAction((team) =>
        updateMemberApi(team.id, currentPublicKey, newPublicKey, name, role),
      ),
  };
});
