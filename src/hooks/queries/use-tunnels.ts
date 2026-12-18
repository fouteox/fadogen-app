import i18n from "i18next";
import { getErrorMessage } from "@/lib/utils";
import { useIsMutating, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { tunnelKeys } from "@/lib/query-keys";
import { tunnelQueries } from "@/lib/queries/tunnels";
import type { TunnelState } from "@/types";

function useTunnelStatuses() {
  return useQuery(tunnelQueries.allStatuses());
}

export function useTunnelState(projectId: string): TunnelState {
  const { data: tunnels } = useTunnelStatuses();
  // Cloudflared reports the URL before the command has installed the proxy route.
  // Keep the link private across workspace changes until that command settles.
  const starting = useIsMutating({ mutationKey: tunnelKeys.start(projectId) }) > 0;
  if (starting) return { status: "starting" };
  return tunnels?.[projectId] ?? { status: "idle" };
}

export function useLocalViteAssets(id: string) {
  return useQuery({
    networkMode: "always",
    queryKey: tunnelKeys.assets(id),
    queryFn: () => api.localViteAssets(id),
    refetchInterval: 5000,
  });
}

export function useStartTunnel(projectId: string) {
  const queryClient = useQueryClient();
  const mutationKey = tunnelKeys.start(projectId);
  const setStatus = (next: (current?: TunnelState) => TunnelState | undefined) => {
    queryClient.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), (old) => {
      const state = next(old?.[projectId]);
      return state ? { ...old, [projectId]: state } : old;
    });
  };
  // Opening a public link requires Internet. Surface a connection failure
  // immediately so reconnecting can never publish the project later.
  const mutation = useMutation({
    networkMode: "always",
    mutationKey,
    mutationFn: (build: boolean) => api.startQuickTunnel(projectId, build),
    onMutate: () => setStatus(() => ({ status: "starting" })),
    onSuccess: (url) => {
      // A newer idle event means the tunnel already closed.
      setStatus((current) =>
        current?.status === "starting" ? { status: "running", url } : undefined,
      );
    },
    onError: (error) => {
      setStatus((current) =>
        current?.status === "failed"
          ? current
          : {
              status: "failed",
              error: getErrorMessage(error, i18n.t("Operation failed")),
            },
      );
    },
  });
  function start(build: boolean) {
    if (!queryClient.isMutating({ mutationKey })) mutation.mutate(build);
  }
  return { start, building: mutation.isPending && mutation.variables };
}

export function useStopTunnel() {
  const queryClient = useQueryClient();

  return useMutation({
    networkMode: "always",
    mutationFn: (projectId: string) => api.stopQuickTunnel(projectId),
    onMutate: (projectId) => {
      const statuses = queryClient.setQueryData<Record<string, TunnelState>>(
        tunnelKeys.statuses(),
        (old) => ({ ...old, [projectId]: { status: "stopping" } }),
      );
      return statuses?.[projectId];
    },
    onSuccess: (_data, projectId, pending) => {
      // Stopping an already absent tunnel succeeds without an idle event.
      // Settle only our own pending entry so a later event or stop wins.
      queryClient.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), (old) =>
        pending && old?.[projectId] === pending
          ? { ...old, [projectId]: { status: "idle" } }
          : undefined,
      );
    },
    onError: () => {
      queryClient.invalidateQueries({ queryKey: tunnelKeys.statuses() });
    },
  });
}
