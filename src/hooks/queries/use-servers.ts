import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { serverKeys } from "@/lib/query-keys";
import { serverQueries } from "@/lib/queries/servers";
import type { Server } from "@/types";

export function useServers(enabled = true) {
  return useQuery({
    ...serverQueries.list(),
    enabled,
  });
}

export function useServerRegions(integrationId: string) {
  return useQuery(serverQueries.regions(integrationId));
}

export function useServerSizes(integrationId: string) {
  return useQuery(serverQueries.sizes(integrationId));
}

export function useServersForIntegration(integrationId: string) {
  return useQuery(serverQueries.forIntegration(integrationId));
}

export function useAddCustomServer() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (params: {
      name: string;
      ip: string;
      username?: string;
      port?: number;
      password?: string;
      sudoPassword?: string;
    }) =>
      api.addCustomServer({
        name: params.name,
        ip: params.ip,
        username: params.username ?? null,
        port: params.port ?? null,
        password: params.password ?? null,
        sudoPassword: params.sudoPassword ?? null,
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

export function useAddProviderServer() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (params: {
      name: string;
      integrationId: string;
      regionSlug: string;
      sizeSlug: string;
    }) => api.addProviderServer(params),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

export function useDeleteServer() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (serverId: string) => api.deleteServer(serverId),
    onSuccess: (_data, serverId) => {
      queryClient.setQueryData<Server[]>(serverKeys.list(), (old) =>
        old?.filter((s) => s.id !== serverId),
      );
    },
  });
}
