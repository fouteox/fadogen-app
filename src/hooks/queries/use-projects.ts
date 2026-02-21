import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { projectKeys } from "@/lib/query-keys";
import { projectQueries } from "@/lib/queries/projects";
import type { Project } from "@/types";

export function useProjects() {
  return useQuery(projectQueries.list());
}

export function useProject(id: string) {
  return useQuery(projectQueries.detail(id));
}

export function useUpdateProject() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      id,
      phpVersion,
      nodeVersion,
    }: {
      id: string;
      phpVersion?: string;
      nodeVersion?: string;
    }) => api.updateProject(id, phpVersion, nodeVersion),
    onSuccess: (updated) => {
      queryClient.setQueryData<Project[]>(projectKeys.list(), (old) =>
        old?.map((p) => (p.id === updated.id ? updated : p)),
      );
      queryClient.setQueryData(projectKeys.detail(updated.id), updated);
    },
  });
}

export function useDeleteProject() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (id: string) => api.deleteProject(id),
    onSuccess: (_data, id) => {
      queryClient.setQueryData<Project[]>(projectKeys.list(), (old) =>
        old?.filter((p) => p.id !== id),
      );
      queryClient.removeQueries({ queryKey: projectKeys.detail(id) });
    },
  });
}

export function useSetSharingPassword() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ projectId, enabled }: { projectId: string; enabled: boolean }) =>
      api.setSharingPassword(projectId, enabled),
    onSuccess: (_data, { projectId }) => {
      queryClient.invalidateQueries({ queryKey: projectKeys.list() });
      queryClient.invalidateQueries({ queryKey: projectKeys.detail(projectId) });
    },
  });
}
