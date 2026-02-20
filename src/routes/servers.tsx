import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Plus, Server } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";
import { Button } from "@/components/ui/button";
import { ServerCard } from "@/components/servers/server-card";
import { AddServerChoiceDialog } from "@/components/servers/add-server-choice-dialog";
import { CustomServerDialog } from "@/components/servers/custom-server-dialog";
import { ProviderServerDialog } from "@/components/servers/provider-server-dialog";
import { DeleteServerDialog } from "@/components/servers/delete-server-dialog";
import { listServers, listIntegrations } from "@/lib/api";
import { isVpsIntegration } from "@/lib/integrations";
import { useBlobData } from "@/hooks/use-blob-data";
import { useTeamsStore } from "@/stores/teams";
import { TEAM_ROLE, type Server as ServerType } from "@/types";

export const Route = createFileRoute("/servers")({
  component: ServersPage,
});

function ServersPage() {
  const { t } = useTranslation();
  const currentTeamId = useTeamsStore((s) => s.currentTeamId);
  const currentTeam = useTeamsStore((s) => s.teams.find((team) => team.id === s.currentTeamId));
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  const { data: servers, reload: reloadServers } = useBlobData(
    currentTeamId,
    listServers,
    [] as ServerType[],
  );
  const { data: hasVpsIntegrations } = useBlobData(
    currentTeamId,
    async () => (await listIntegrations()).some(isVpsIntegration),
    false,
  );

  const [choiceOpen, setChoiceOpen] = useState(false);
  const [customOpen, setCustomOpen] = useState(false);
  const [providerOpen, setProviderOpen] = useState(false);
  const [deleteServer, setDeleteServer] = useState<ServerType | null>(null);

  if (!currentTeamId) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Servers")} />
        <Empty className="flex-1">
          <EmptyHeader>
            <EmptyMedia variant="icon">
              <Server />
            </EmptyMedia>
            <EmptyTitle>{t("No team selected")}</EmptyTitle>
            <EmptyDescription>{t("Select a team first to manage servers.")}</EmptyDescription>
          </EmptyHeader>
        </Empty>
      </div>
    );
  }

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Servers")}
        actions={
          isAdmin && (
            <Button
              variant="outline"
              size="icon"
              className="size-7"
              onClick={() => setChoiceOpen(true)}
            >
              <Plus className="size-4" />
            </Button>
          )
        }
      />

      {servers.length === 0 ? (
        <Empty className="flex-1">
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

      <CustomServerDialog
        open={customOpen}
        onOpenChange={setCustomOpen}
        onSuccess={reloadServers}
      />

      <ProviderServerDialog
        open={providerOpen}
        onOpenChange={setProviderOpen}
        onSuccess={reloadServers}
      />

      {deleteServer && (
        <DeleteServerDialog
          open={!!deleteServer}
          onOpenChange={(v) => {
            if (!v) setDeleteServer(null);
          }}
          server={deleteServer}
          onSuccess={() => {
            setDeleteServer(null);
            void reloadServers();
          }}
        />
      )}
    </div>
  );
}
