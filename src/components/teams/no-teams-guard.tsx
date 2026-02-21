import { useState } from "react";
import { useTranslation } from "react-i18next";
import { debug } from "@tauri-apps/plugin-log";
import { useQuery } from "@tanstack/react-query";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useSettings } from "@/hooks/queries/use-settings";
import { teamQueries } from "@/lib/queries/teams";
import { TeamDialog } from "./team-dialog";
import { JoinTeamDialog } from "./join-team-dialog";

type SubDialog = "none" | "create" | "join";

export function NoTeamsGuard() {
  const { t } = useTranslation();
  const { data: settings } = useSettings();
  const onboardingCompleted = !!settings?.onboardingCompleted;

  const {
    data: teams = [],
    isLoading,
    isFetching,
    isError,
  } = useQuery({
    ...teamQueries.list(),
    enabled: onboardingCompleted,
    // Force refetch when enabling to avoid serving stale cached [] from TeamSelector
    staleTime: 0,
  });

  const [subDialog, setSubDialog] = useState<SubDialog>("none");

  const shouldShow =
    teams.length === 0 && !isLoading && !isFetching && !isError && onboardingCompleted;

  void debug(
    `[NoTeamsGuard] teamsCount=${teams.length} isLoading=${isLoading} isFetching=${isFetching} isError=${isError} onboardingCompleted=${onboardingCompleted} shouldShow=${shouldShow}`,
  );

  if (!shouldShow) {
    return null;
  }

  return (
    <>
      <Dialog open>
        <DialogContent showCloseButton={false}>
          <DialogHeader>
            <DialogTitle>{t("No team found")}</DialogTitle>
            <DialogDescription>
              {t(
                "You need to be part of a team to continue. Create a new team or join an existing one.",
              )}
            </DialogDescription>
          </DialogHeader>
          <div className="flex gap-3">
            <Button className="flex-1" onClick={() => setSubDialog("create")}>
              {t("Create a team")}
            </Button>
            <Button variant="outline" className="flex-1" onClick={() => setSubDialog("join")}>
              {t("Join a team")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>

      <TeamDialog
        open={subDialog === "create"}
        onOpenChange={(open) => {
          if (!open) setSubDialog("none");
        }}
      />

      <JoinTeamDialog
        open={subDialog === "join"}
        onOpenChange={(open) => {
          if (!open) setSubDialog("none");
        }}
      />
    </>
  );
}
