import { useState } from "react";
import { error } from "@tauri-apps/plugin-log";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
// TODO: Re-enable when team creation is implemented
// import { Plus } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
// import { GlassIconButton } from "@/components/glass-icon-button";
import { TeamCard } from "@/components/teams/team-card";
// import { TeamDialog } from "@/components/teams/team-dialog";
import { useTeamsStore } from "@/stores/teams";

export const Route = createFileRoute("/teams/")({
  component: TeamsPage,
});

function TeamsPage() {
  const { t } = useTranslation();
  // const [isAddDialogOpen, setIsAddDialogOpen] = useState(false);
  const [syncingTeamId, setSyncingTeamId] = useState<string | null>(null);

  const teams = useTeamsStore((s) => s.teams);
  const isLoading = useTeamsStore((s) => s.isLoading);
  // const selectTeam = useTeamsStore((s) => s.selectTeam);
  const syncTeam = useTeamsStore((s) => s.syncTeam);

  const handleSync = async (teamId: string) => {
    setSyncingTeamId(teamId);
    try {
      await syncTeam(teamId);
    } catch (err) {
      void error(`Failed to sync team: ${err}`);
    } finally {
      setSyncingTeamId(null);
    }
  };

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Teams")}
        // TODO: Re-enable team creation button when implemented
        // actions={
        //   <GlassIconButton
        //     onClick={() => setIsAddDialogOpen(true)}
        //     title={t("Add a team")}
        //   >
        //     <Plus className="size-5" strokeWidth={1.5} />
        //   </GlassIconButton>
        // }
      />

      <div className="flex-1 overflow-y-auto px-2">
        {isLoading ? (
          <div className="flex flex-1 items-center justify-center p-8">
            <p className="text-muted-foreground">{t("Loading...")}</p>
          </div>
        ) : (
          <div className="flex flex-col">
            {teams.map((team) => (
              <TeamCard
                key={team.id}
                team={team}
                onSync={team.syncUrl ? () => handleSync(team.id) : undefined}
                isSyncing={syncingTeamId === team.id}
              />
            ))}
          </div>
        )}
      </div>

      {/* TODO: Re-enable team creation dialog when implemented */}
      {/* <TeamDialog
        open={isAddDialogOpen}
        onOpenChange={setIsAddDialogOpen}
        onSuccess={(team) => selectTeam(team.id)}
      /> */}
    </div>
  );
}
