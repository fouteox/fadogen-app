import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Plus, Server } from "lucide-react";
import { serverQueries } from "@/lib/queries/servers";
import { integrationQueries } from "@/lib/queries/integrations";
import { Toolbar } from "@/components/toolbar";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServerCard } from "@/components/servers/server-card";
import { AddServerChoiceDialog } from "@/components/servers/add-server-choice-dialog";
import { CustomServerDialog } from "@/components/servers/custom-server-dialog";
import { ProviderServerDialog } from "@/components/servers/provider-server-dialog";
import { DeleteServerDialog } from "@/components/servers/delete-server-dialog";
import { useServers } from "@/hooks/queries/use-servers";
import { useIntegrations, useIsVpsIntegration } from "@/hooks/queries/use-integrations";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { TEAM_ROLE, type Server as ServerType } from "@/types";

export const Route = createFileRoute("/servers/")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(serverQueries.list()),
      queryClient.ensureQueryData(integrationQueries.list()),
    ]),
  component: ServersPage,
});

function ServersPage() {
  const { t } = useTranslation();
  const currentTeam = useCurrentTeam();
  const currentTeamId = currentTeam?.id ?? null;
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  const { data: servers = [] } = useServers(!!currentTeamId);
  const { data: integrations = [] } = useIntegrations(!!currentTeamId);
  const isVpsIntegration = useIsVpsIntegration();
  const hasVpsIntegrations = integrations.some(isVpsIntegration);

  const [choiceOpen, setChoiceOpen] = useState(false);
  const [customOpen, setCustomOpen] = useState(false);
  const [providerOpen, setProviderOpen] = useState(false);
  const [deleteServer, setDeleteServer] = useState<ServerType | null>(null);

  if (!currentTeamId) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Servers")} />
        <div className="flex-1 overflow-y-auto px-2 space-y-4">
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Server />
              </EmptyMedia>
              <EmptyTitle>{t("No team selected")}</EmptyTitle>
              <EmptyDescription>{t("Select a team first to manage servers.")}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        </div>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Servers")}
        actions={
          isAdmin && (
            <GlassIconButton onClick={() => setChoiceOpen(true)}>
              <Plus className="size-4" />
            </GlassIconButton>
          )
        }
      />

      {servers.length === 0 ? (
        <div className="flex-1 overflow-y-auto px-2 space-y-4">
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Server />
              </EmptyMedia>
              <EmptyTitle>{t("No servers")}</EmptyTitle>
              <EmptyDescription>
                {isAdmin
                  ? t("Add your first server to get started.")
                  : t("No servers have been added yet.")}
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        </div>
      ) : (
        <div className="flex-1 overflow-y-auto p-4">
          <div className="grid grid-cols-3 gap-3">
            {servers.map((server) => (
              <ServerCard
                key={server.id}
                server={server}
                onDelete={isAdmin ? () => setDeleteServer(server) : undefined}
              />
            ))}
          </div>
        </div>
      )}

      <AddServerChoiceDialog
        open={choiceOpen}
        onOpenChange={setChoiceOpen}
        hasVpsIntegrations={hasVpsIntegrations}
        onCustom={() => setCustomOpen(true)}
        onProvider={() => setProviderOpen(true)}
      />

      <CustomServerDialog open={customOpen} onOpenChange={setCustomOpen} />

      <ProviderServerDialog open={providerOpen} onOpenChange={setProviderOpen} />

      {deleteServer && (
        <DeleteServerDialog
          open={!!deleteServer}
          onOpenChange={(v) => {
            if (!v) setDeleteServer(null);
          }}
          server={deleteServer}
          onSuccess={() => setDeleteServer(null)}
        />
      )}
    </div>
  );
}
