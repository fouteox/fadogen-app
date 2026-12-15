import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { tunnelKeys } from "@/lib/query-keys";
import { tunnelQueries } from "@/lib/queries/tunnels";
import type { TunnelState } from "@/types";

function useTunnelStatuses() {
  return useQuery(tunnelQueries.allStatuses());
}

export function useTunnelState(projectId: string): TunnelState {
  const { data: tunnels } = useTunnelStatuses();
  return tunnels?.[projectId] ?? { status: "idle" };
}

export function useLocalViteAssets(id: string) {
  return useQuery({
    queryKey: tunnelKeys.assets(id),
    queryFn: () => api.localViteAssets(id),
    refetchInterval: 5000,
  });
}

export function useStartTunnel(build = false) {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (projectId: string) => api.startQuickTunnel(projectId, build),
    onMutate: (projectId) => {
      queryClient.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), (old) => ({
        ...old,
        [projectId]: { status: "starting" },
      }));
    },
    onError: (_err, projectId) => {
      queryClient.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), (old) => ({
        ...old,
        [projectId]: { status: "idle" },
      }));
    },
  });
}

export function useStopTunnel() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (projectId: string) => api.stopQuickTunnel(projectId),
    onMutate: (projectId) => {
      queryClient.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), (old) => ({
        ...old,
        [projectId]: { status: "stopping" },
      }));
    },
    onError: () => {
      queryClient.invalidateQueries({ queryKey: tunnelKeys.statuses() });
    },
  });
}
