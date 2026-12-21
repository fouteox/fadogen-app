import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Pencil, Trash2 } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServerOverview } from "@/components/servers/server-overview";
import { ServerProvisioningView } from "@/components/servers/server-provisioning-view";
import { RenameServerDialog } from "@/components/servers/rename-server-dialog";
import { DeleteServerDialog } from "@/components/servers/delete-server-dialog";
import { teamQueries } from "@/lib/queries/teams";
import { TeamPermissionsError } from "@/components/teams/team-permissions-error";
import { useServer } from "@/hooks/queries/use-servers";
import { useServerProvisioning } from "@/hooks/use-server-provisioning";
import { TEAM_ROLE, type Server } from "@/types";

export function ServerDetail({ id }: { id: string }) {
  const { t } = useTranslation();

  const { data: server } = useServer(id);
  const team = useQuery(teamQueries.currentTeam());
  const isAdmin = team.isSuccess && team.data?.role === TEAM_ROLE.ADMIN;

  const provisioning = useServerProvisioning(server ?? null, isAdmin);

  if (!server) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Server")} showBack />
        <div className="flex flex-1 items-center justify-center px-4">
          <p className="text-muted-foreground text-sm">{t("This server no longer exists.")}</p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <Toolbar
        title={server.name}
        showBack
        actions={isAdmin && <ServerActions key={server.id} server={server} />}
      />

      <div className="flex min-h-0 flex-1 flex-col px-6 pb-6">
        {team.isError && (
          <div className="pt-2">
            <TeamPermissionsError team={team} />
          </div>
        )}
        {provisioning.phase === "provisioned" ? (
          <ServerOverview server={server} isAdmin={isAdmin} />
        ) : (
          <ServerProvisioningView server={server} provisioning={provisioning} isAdmin={isAdmin} />
        )}
      </div>
    </div>
  );
}

function ServerActions({ server }: { server: Server }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [renameOpen, setRenameOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);
  return (
    <>
      <GlassIconButton onClick={() => setRenameOpen(true)} title={t("Rename server")}>
        <Pencil className="size-4" />
      </GlassIconButton>
      <GlassIconButton onClick={() => setDeleteOpen(true)} title={t("Delete server")}>
        <Trash2 className="size-4" />
      </GlassIconButton>
      <RenameServerDialog open={renameOpen} onOpenChange={setRenameOpen} server={server} />
      <DeleteServerDialog
        open={deleteOpen}
        onOpenChange={setDeleteOpen}
        server={server}
        onSuccess={() => navigate({ to: "/servers" })}
      />
    </>
  );
}
