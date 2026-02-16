import i18n from "i18next";
import { error } from "@tauri-apps/plugin-log";
import { create } from "zustand";
import {
  getTeam,
  removeMember as removeMemberApi,
  updateMemberRole as updateMemberRoleApi,
  updateMember as updateMemberApi,
} from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import type { Team, TeamRole } from "@/types";

interface CurrentTeamState {
  team: Team | null;
  isLoading: boolean;
  error: string | null;

  // Actions
  setTeam: (team: Team | null) => void;
  loadTeam: (teamId: string) => Promise<void>;
  clear: () => void;

  // Member management
  removeMember: (publicKey: string) => Promise<void>;
  updateMemberRole: (publicKey: string, role: TeamRole) => Promise<void>;
  updateMember: (
    currentPublicKey: string,
    newPublicKey: string,
    name: string,
    role: TeamRole
  ) => Promise<void>;
}

export const useCurrentTeamStore = create<CurrentTeamState>()((set, get) => {
  const withTeamAction = async (action: (team: Team) => Promise<unknown>) => {
    const { team } = get();
    if (!team) {
      throw new Error("No team loaded");
    }

    try {
      set({ isLoading: true, error: null });
      await action(team);
      const updatedTeam = await getTeam(team.id);
      set({ team: updatedTeam, isLoading: false });
    } catch (error) {
      set({ isLoading: false });
      throw error;
    }
  };

  return {
    team: null,
    isLoading: false,
    error: null,

    setTeam: (team: Team | null) => {
      set({ team, isLoading: false, error: null });
    },

    loadTeam: async (teamId: string) => {
      try {
        set({ isLoading: true, error: null });
        const team = await getTeam(teamId);
        set({ team, isLoading: false });
      } catch (err) {
        void error(`Failed to load team: ${err}`);
        const message = getErrorMessage(err, i18n.t("Failed to load the team"));
        set({ team: null, isLoading: false, error: message });
      }
    },

    clear: () => {
      set({ team: null, isLoading: false, error: null });
    },

    removeMember: (publicKey) =>
      withTeamAction((team) => removeMemberApi(team.id, publicKey)),

    updateMemberRole: (publicKey, role) =>
      withTeamAction((team) => updateMemberRoleApi(team.id, publicKey, role)),

    updateMember: (currentPublicKey, newPublicKey, name, role) =>
      withTeamAction((team) =>
        updateMemberApi(team.id, currentPublicKey, newPublicKey, name, role)
      ),
  };
});
