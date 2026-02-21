import { useCallback } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  createTeam as apiCreateTeam,
  updateTeam as apiUpdateTeam,
  selectTeam as apiSelectTeam,
  deleteTeam as apiDeleteTeam,
  removeMember as removeMemberApi,
  updateMemberRole as updateMemberRoleApi,
  updateMember as updateMemberApi,
  createInvitation as apiCreateInvitation,
  confirmInvitation as apiConfirmInvitation,
  joinTeam as apiJoinTeam,
} from "@/lib/api";
import { teamQueries } from "@/lib/queries/teams";
import { teamKeys, integrationKeys, serverKeys } from "@/lib/query-keys";
import type { Team, TeamRole } from "@/types";

export function useTeamsList() {
  const { data = [], isLoading, isFetching, isError } = useQuery(teamQueries.list());
  return { teams: data, isLoading, isFetching, isError };
}

export function useCurrentTeam(): Team | null {
  const { data = null } = useQuery(teamQueries.currentTeam());
  return data;
}

export function useTeamDetail(id: string) {
  const { data = null } = useQuery(teamQueries.detail(id));
  return { team: data };
}

export function useCreateTeam() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ name, description }: { name: string; description: string }) =>
      apiCreateTeam(name, description),
    onMutate: async () => {
      await queryClient.cancelQueries({ queryKey: teamKeys.list() });
      await queryClient.cancelQueries({ queryKey: teamKeys.currentTeam() });
    },
    onSuccess: (newTeam) => {
      queryClient.setQueryData<Team[]>(teamKeys.list(), (old) => [...(old ?? []), newTeam]);
      if (!queryClient.getQueryData<Team | null>(teamKeys.currentTeam())) {
        queryClient.setQueryData<Team>(teamKeys.currentTeam(), newTeam);
      }
    },
  });
}

export function useUpdateTeam() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ id, name, description }: { id: string; name: string; description: string }) =>
      apiUpdateTeam(id, name, description),
    onSuccess: (updatedTeam) => {
      queryClient.setQueryData<Team[]>(teamKeys.list(), (old) =>
        old?.map((t) => (t.id === updatedTeam.id ? updatedTeam : t)),
      );
      queryClient.setQueryData<Team>(teamKeys.detail(updatedTeam.id), updatedTeam);
      const current = queryClient.getQueryData<Team | null>(teamKeys.currentTeam());
      if (current?.id === updatedTeam.id) {
        queryClient.setQueryData<Team>(teamKeys.currentTeam(), updatedTeam);
      }
    },
  });
}

export function useSelectTeam() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (teamId: string) => apiSelectTeam(teamId),
    onMutate: async (teamId) => {
      await queryClient.cancelQueries({ queryKey: teamKeys.currentTeam() });
      const previous = queryClient.getQueryData<Team>(teamKeys.currentTeam());
      const teams = queryClient.getQueryData<Team[]>(teamKeys.list());
      const team = teams?.find((t) => t.id === teamId);
      if (team) {
        queryClient.setQueryData(teamKeys.currentTeam(), team);
      }
      return { previous };
    },
    onError: (_err, _teamId, context) => {
      if (context?.previous) {
        queryClient.setQueryData(teamKeys.currentTeam(), context.previous);
      }
    },
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: teamKeys.currentTeam() });
      queryClient.invalidateQueries({ queryKey: integrationKeys.all });
      queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

export function useDeleteTeam() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (teamId: string) => apiDeleteTeam(teamId),
    onSuccess: (_data, teamId) => {
      queryClient.setQueryData<Team[]>(teamKeys.list(), (old) =>
        old?.filter((t) => t.id !== teamId),
      );
    },
  });
}

export function useRemoveMember() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ teamId, publicKey }: { teamId: string; publicKey: string }) =>
      removeMemberApi(teamId, publicKey),
    onSuccess: (_data, { teamId }) => {
      queryClient.invalidateQueries({ queryKey: teamKeys.detail(teamId) });
    },
  });
}

export function useUpdateMemberRole() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      teamId,
      publicKey,
      role,
    }: {
      teamId: string;
      publicKey: string;
      role: TeamRole;
    }) => updateMemberRoleApi(teamId, publicKey, role),
    onSuccess: (_data, { teamId }) => {
      queryClient.invalidateQueries({ queryKey: teamKeys.detail(teamId) });
    },
  });
}

export function useUpdateMember() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      teamId,
      currentPublicKey,
      newPublicKey,
      name,
      role,
    }: {
      teamId: string;
      currentPublicKey: string;
      newPublicKey: string;
      name: string;
      role: TeamRole;
    }) => updateMemberApi(teamId, currentPublicKey, newPublicKey, name, role),
    onSuccess: (_data, { teamId }) => {
      queryClient.invalidateQueries({ queryKey: teamKeys.detail(teamId) });
    },
  });
}

export function useCreateInvitation() {
  return useMutation({
    mutationFn: (teamId: string) => apiCreateInvitation(teamId),
  });
}

export function useConfirmInvitation() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ inviteId, code }: { inviteId: string; code: string }) =>
      apiConfirmInvitation(inviteId, code),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: teamKeys.all });
    },
  });
}

export function useJoinTeam() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ inviteCode, userName }: { inviteCode: string; userName: string }) =>
      apiJoinTeam(inviteCode, userName),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: teamKeys.all });
    },
  });
}

export function useRefreshTeams() {
  const queryClient = useQueryClient();
  return useCallback(
    () => queryClient.invalidateQueries({ queryKey: teamKeys.all }),
    [queryClient],
  );
}
