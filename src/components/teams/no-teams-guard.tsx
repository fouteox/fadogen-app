import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useTeamsStore } from "@/stores/teams";
import { useSettingsStore } from "@/stores/settings";
import { TeamDialog } from "./team-dialog";
import { JoinTeamDialog } from "./join-team-dialog";

type SubDialog = "none" | "create" | "join";

export function NoTeamsGuard() {
  const { t } = useTranslation();
  const teams = useTeamsStore((s) => s.teams);
  const isLoading = useTeamsStore((s) => s.isLoading);
  const settings = useSettingsStore((s) => s.settings);
  const [subDialog, setSubDialog] = useState<SubDialog>("none");

  const shouldShow =
    teams.length === 0 && !isLoading && !!settings?.onboardingCompleted;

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
            <Button
              className="flex-1"
              onClick={() => setSubDialog("create")}
            >
              {t("Create a team")}
            </Button>
            <Button
              variant="outline"
              className="flex-1"
              onClick={() => setSubDialog("join")}
            >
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
