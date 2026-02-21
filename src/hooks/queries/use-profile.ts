import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { profileKeys } from "@/lib/query-keys";
import { profileQueries } from "@/lib/queries/profile";

export function useGithubConnected() {
  return useQuery(profileQueries.githubConnected());
}

export function useSaveGithubToken() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (token: string) => api.saveGitHubToken(token),
    onSuccess: () => {
      queryClient.setQueryData(profileKeys.githubConnected(), true);
    },
  });
}

export function useDeleteGithubToken() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: () => api.deleteGitHubToken(),
    onSuccess: () => {
      queryClient.setQueryData(profileKeys.githubConnected(), false);
    },
  });
}
