import { useState } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Plus } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { TeamCard } from "@/components/teams/team-card";
import { TeamActionDialog } from "@/components/teams/team-action-dialog";
import { TeamDialog } from "@/components/teams/team-dialog";
import { JoinTeamDialog } from "@/components/teams/join-team-dialog";
import { useTeamsStore } from "@/stores/teams";

export const Route = createFileRoute("/teams/")({
  component: TeamsPage,
});

function TeamsPage() {
  const { t } = useTranslation();
  const [isChoiceDialogOpen, setIsChoiceDialogOpen] = useState(false);
  const [isCreateDialogOpen, setIsCreateDialogOpen] = useState(false);
  const [isJoinDialogOpen, setIsJoinDialogOpen] = useState(false);

  const teams = useTeamsStore((s) => s.teams);
  const isLoading = useTeamsStore((s) => s.isLoading);

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Teams")}
        actions={
          <GlassIconButton
            onClick={() => setIsChoiceDialogOpen(true)}
            title={t("Create or join a team")}
          >
            <Plus className="size-5" />
          </GlassIconButton>
        }
      />

      <div className="flex-1 overflow-y-auto px-2">
        {isLoading ? (
          <div className="flex flex-1 items-center justify-center p-8">
            <p className="text-muted-foreground">{t("Loading...")}</p>
          </div>
        ) : (
          <div className="flex flex-col gap-2">
            {teams.map((team) => (
              <TeamCard key={team.id} team={team} />
            ))}
          </div>
        )}
      </div>

      <TeamActionDialog
        open={isChoiceDialogOpen}
        onOpenChange={setIsChoiceDialogOpen}
        onCreateTeam={() => setIsCreateDialogOpen(true)}
        onJoinTeam={() => setIsJoinDialogOpen(true)}
      />

      <TeamDialog
        open={isCreateDialogOpen}
        onOpenChange={setIsCreateDialogOpen}
      />

      <JoinTeamDialog
        open={isJoinDialogOpen}
        onOpenChange={setIsJoinDialogOpen}
      />
    </div>
  );
}
