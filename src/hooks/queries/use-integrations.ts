import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import * as api from "@/lib/api";
import { integrationKeys, serverKeys, teamKeys } from "@/lib/query-keys";
import { integrationQueries } from "@/lib/queries/integrations";
import type { IntegrationCredentials, IntegrationType, ServerStrategy } from "@/types";

export function useProviders() {
  return useQuery(integrationQueries.providers());
}

export function useIntegrations(enabled = true) {
  return useQuery({
    ...integrationQueries.list(),
    enabled,
  });
}

export function useProviderCapabilities(type: IntegrationType) {
  return useQuery(integrationQueries.providerCapabilities(type));
}

function useVpsProviderTypes() {
  return useQuery(integrationQueries.vpsProviders());
}

export function useIsVpsIntegration() {
  const { data: vpsTypes = [] } = useVpsProviderTypes();
  return (integration: { provider: IntegrationType }) => vpsTypes.includes(integration.provider);
}

export function useAddIntegration() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      provider,
      credentials,
    }: {
      provider: IntegrationType;
      credentials: IntegrationCredentials;
    }) => api.addIntegration(provider, credentials),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: integrationKeys.all });
    },
  });
}

export function useUpdateIntegration() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      integrationId,
      provider,
      credentials,
    }: {
      integrationId: string;
      provider: IntegrationType;
      credentials: IntegrationCredentials;
    }) => api.updateIntegration(integrationId, provider, credentials),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: integrationKeys.all });
      // Integrations live in the team blob; refresh team views so the
      // credential-rotation status (e.g. pending → rotated) updates live.
      queryClient.invalidateQueries({ queryKey: teamKeys.all });
    },
  });
}

export function useDeleteIntegration() {
  const queryClient = useQueryClient();

  return useMutation({
    mutationFn: ({
      integrationId,
      serverStrategy,
    }: {
      integrationId: string;
      serverStrategy: ServerStrategy;
    }) => api.deleteIntegration(integrationId, serverStrategy),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: integrationKeys.all });
      queryClient.invalidateQueries({ queryKey: serverKeys.all });
    },
  });
}
