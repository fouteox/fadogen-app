import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Plug } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { ProviderCard } from "@/components/integrations/provider-card";
import { IntegrationDialog } from "@/components/integrations/integration-dialog";
import { PROVIDERS, type ProviderInfo } from "@/lib/integrations";
import { listIntegrations } from "@/lib/api";
import { useBlobData } from "@/hooks/use-blob-data";
import { useTeamsStore } from "@/stores/teams";
import { TEAM_ROLE, type Integration } from "@/types";

export const Route = createFileRoute("/integrations")({
  component: IntegrationsPage,
});

function IntegrationsPage() {
  const { t } = useTranslation();
  const currentTeamId = useTeamsStore((s) => s.currentTeamId);
  const currentTeam = useTeamsStore((s) => s.teams.find((team) => team.id === s.currentTeamId));
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  const { data: integrations, reload: reloadIntegrations } = useBlobData(
    currentTeamId,
    listIntegrations,
    [] as Integration[],
  );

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
          {PROVIDERS.map((provider) => (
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
          onSuccess={reloadIntegrations}
        />
      )}
    </div>
  );
}
