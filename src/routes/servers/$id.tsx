import { useState } from "react";
import { createFileRoute, useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Pencil, Trash2 } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServerOverview } from "@/components/servers/server-overview";
import { ServerProvisioningView } from "@/components/servers/server-provisioning-view";
import { RenameServerDialog } from "@/components/servers/rename-server-dialog";
import { DeleteServerDialog } from "@/components/servers/delete-server-dialog";
import { serverQueries } from "@/lib/queries/servers";
import { useServer } from "@/hooks/queries/use-servers";
import { useServerProvisioning } from "@/hooks/use-server-provisioning";
import { useCurrentTeam } from "@/hooks/queries/use-teams";
import { TEAM_ROLE } from "@/types";

export const Route = createFileRoute("/servers/$id")({
  loader: ({ context: { queryClient } }) =>
    queryClient.query({ ...serverQueries.list(), staleTime: "static" }),
  component: ServerDetailPage,
});

function ServerDetailPage() {
  const { id } = Route.useParams();
  const { t } = useTranslation();
  const navigate = useNavigate();

  const { data: server } = useServer(id);
  const currentTeam = useCurrentTeam();
  const isAdmin = currentTeam?.role === TEAM_ROLE.ADMIN;

  const provisioning = useServerProvisioning(server ?? null, isAdmin);

  const [renameOpen, setRenameOpen] = useState(false);
  const [deleteOpen, setDeleteOpen] = useState(false);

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
        actions={
          isAdmin && (
            <>
              <GlassIconButton onClick={() => setRenameOpen(true)} title={t("Rename server")}>
                <Pencil className="size-4" />
              </GlassIconButton>
              <GlassIconButton onClick={() => setDeleteOpen(true)} title={t("Delete server")}>
                <Trash2 className="size-4" />
              </GlassIconButton>
            </>
          )
        }
      />

      <div className="flex min-h-0 flex-1 flex-col px-6 pb-6">
        {provisioning.phase === "provisioned" ? (
          <ServerOverview server={server} isAdmin={isAdmin} />
        ) : (
          <ServerProvisioningView server={server} provisioning={provisioning} isAdmin={isAdmin} />
        )}
      </div>

      <RenameServerDialog
        open={isAdmin && renameOpen}
        onOpenChange={setRenameOpen}
        server={server}
      />
      <DeleteServerDialog
        open={isAdmin && deleteOpen}
        onOpenChange={setDeleteOpen}
        server={server}
        onSuccess={() => navigate({ to: "/servers" })}
      />
    </div>
  );
}
