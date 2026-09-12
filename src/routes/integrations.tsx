import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Plug } from "lucide-react";
import { integrationQueries } from "@/lib/queries/integrations";
import { useProviders } from "@/hooks/queries/use-integrations";
import { Toolbar } from "@/components/toolbar";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { ProviderCard } from "@/components/integrations/provider-card";
import { IntegrationDialog } from "@/components/integrations/integration-dialog";
import type { ProviderInfo } from "@/lib/integrations";
import { useIntegrations } from "@/hooks/queries/use-integrations";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { TEAM_ROLE, type Integration } from "@/types";

export const Route = createFileRoute("/integrations")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.query({ ...integrationQueries.list(), staleTime: "static" }),
      queryClient.query({ ...integrationQueries.providers(), staleTime: "static" }),
    ]),
  component: IntegrationsPage,
});

function IntegrationsPage() {
  const { t } = useTranslation();
  const currentTeam = useCurrentTeam();
  const currentTeamId = currentTeam?.id ?? null;
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  const { data: integrations = [] } = useIntegrations(!!currentTeamId);
  const { data: providers = [] } = useProviders();

  const [selectedProvider, setSelectedProvider] = useState<ProviderInfo | null>(null);
  const [dialogOpen, setDialogOpen] = useState(false);

  function getIntegrationForProvider(provider: ProviderInfo): Integration | null {
    return integrations.find((i) => i.provider === provider.type) ?? null;
  }

  function handleCardClick(provider: ProviderInfo) {
    setSelectedProvider(provider);
    setDialogOpen(true);
  }

  if (!currentTeamId) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Integrations")} />
        <Empty className="flex-1">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Plug />
            </EmptyMedia>
            <EmptyTitle>{t("No team selected")}</EmptyTitle>
            <EmptyDescription>{t("Select a team first to manage integrations.")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Integrations")} />
      <div className="flex-1 overflow-y-auto p-4">
        <div className="grid grid-cols-3 gap-3">
          {providers.map((provider) => (
            <ProviderCard
              key={provider.type}
              provider={provider}
              integration={getIntegrationForProvider(provider)}
              onClick={isAdmin ? () => handleCardClick(provider) : undefined}
            />
          ))}
        </div>
      </div>

      {selectedProvider && (
        <IntegrationDialog
          open={dialogOpen}
          onOpenChange={setDialogOpen}
          provider={selectedProvider}
          integration={getIntegrationForProvider(selectedProvider)}
        />
      )}
    </div>
  );
}
