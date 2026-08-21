import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { serverKeys } from "@/lib/query-keys";
import { serverQueries } from "@/lib/queries/servers";
import type { QueryClient } from "@tanstack/react-query";
import { useProvisioningStore } from "@/stores/provisioning";
import { SERVER_STATUS, type Server, type TunnelConfigParams } from "@/types";

/**
 * Optimistically inserts a freshly created server into the cached list so the
 * caller can navigate to its dedicated page immediately, before the
 * broadcast-driven refetch lands. Idempotent if the server is already present.
 */
function insertServerIntoList(queryClient: QueryClient, server: Server) {
  queryClient.setQueryData<Server[]>(serverKeys.list(), (old) =>
    old?.some((s) => s.id === server.id) ? old : [...(old ?? []), server],
  );
}

export function useServers(enabled = true) {
  return useQuery({
    ...serverQueries.list(),
    enabled,
  });
}

/** Selects a single server from the team's server list by id. */
export function useServer(id: string) {
  return useQuery({
    ...serverQueries.list(),
    select: (servers) => servers.find((s) => s.id === id) ?? null,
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

/** Lists the DNS zones of a Cloudflare integration, for choosing a tunnel's SSH hostname. */
export function useCloudflareZones(integrationId: string) {
  return useQuery(serverQueries.cloudflareZones(integrationId));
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
      agentPublicKey?: string;
      tunnel?: TunnelConfigParams | null;
    }) =>
      api.addCustomServer({
        name: params.name,
        ip: params.ip,
        username: params.username ?? null,
        port: params.port ?? null,
        password: params.password ?? null,
        sudoPassword: params.sudoPassword ?? null,
        agentPublicKey: params.agentPublicKey ?? null,
        tunnel: params.tunnel ?? null,
      }),
    onSuccess: (server) => {
      insertServerIntoList(queryClient, server);
      void queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

/**
 * Lists the public-key identities in the user's local SSH agent, for selecting
 * a manual server's initial credential. Returns an empty list when no agent is
 * available (the UI then steers the user to a password).
 */
export function useSshAgentIdentities(enabled: boolean) {
  return useQuery({
    queryKey: serverKeys.agentIdentities(),
    queryFn: () => api.listSshAgentIdentities(),
    enabled,
    staleTime: 0,
    gcTime: 0,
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
      tunnel?: TunnelConfigParams | null;
    }) => api.addProviderServer({ ...params, tunnel: params.tunnel ?? null }),
    onSuccess: (server) => {
      insertServerIntoList(queryClient, server);
      void queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

/**
 * Polls the provider for a pending server's IP while it is `waiting_for_ip`.
 * Only the resolving client (an admin) should poll; others receive the update
 * via team sync. When the IP is assigned, the server list is invalidated so the
 * card reflects the new address and `created` status.
 */
export function useResolveServerIp(server: Pick<Server, "id" | "status">, enabled: boolean) {
  const queryClient = useQueryClient();
  const shouldPoll = enabled && server.status === SERVER_STATUS.WAITING_FOR_IP;

  return useQuery({
    queryKey: serverKeys.ipResolution(server.id),
    queryFn: async () => {
      const updated = await api.refreshServerIp(server.id);
      if (updated.status !== SERVER_STATUS.WAITING_FOR_IP) {
        await queryClient.invalidateQueries({ queryKey: serverKeys.list() });
      }
      return updated;
    },
    enabled: shouldPoll,
    refetchInterval: (query) =>
      query.state.data && query.state.data.status !== SERVER_STATUS.WAITING_FOR_IP ? false : 5000,
    refetchOnWindowFocus: false,
    gcTime: 0,
  });
}

export function useProvisionServer() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: (serverId: string) => api.provisionServer(serverId),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

export function useCancelProvisioning() {
  return useMutation({
    mutationFn: (serverId: string) => api.cancelProvisioning(serverId),
  });
}

/**
 * Retries a server's failed (or still-pending) SSH-key rotation. The rotation
 * runs in the background and broadcasts its state transitions, so the rotation
 * guide refreshes on its own via `team:blob-updated`.
 */
export function useRetryServerRotation() {
  return useMutation({
    mutationFn: (serverId: string) => api.retryServerRotation(serverId),
  });
}

export function useConfigureServerDnsProvider() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ serverId, integrationId }: { serverId: string; integrationId: string }) =>
      api.configureServerDnsProvider(serverId, integrationId),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}

export function useRenameServer() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({ serverId, name }: { serverId: string; name: string }) =>
      api.renameServer(serverId, name),
    onSuccess: (_data, { serverId, name }) => {
      queryClient.setQueryData<Server[]>(serverKeys.list(), (old) =>
        old?.map((s) => (s.id === serverId ? { ...s, name } : s)),
      );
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
      // Drop the deleted server's buffered logs/progress and auto-start flag.
      const store = useProvisioningStore.getState();
      store.clear(serverId);
      store.clearStarted(serverId);
    },
  });
}
