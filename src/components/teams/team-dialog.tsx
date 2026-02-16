import { useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { getErrorMessage } from "@/lib/utils";
import { useNavigate } from "@tanstack/react-router";
import { createTeam, updateTeam } from "@/lib/api";
import { useTeamsStore } from "@/stores/teams";
import { useCurrentTeamStore } from "@/stores/current-team";
import type { Team } from "@/types";
import { TeamFormFields } from "./team-form-fields";

interface TeamDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  team?: Team; // undefined = mode add, defined = mode edit
  onSuccess?: (team: Team) => void;
}

export function TeamDialog({
  open,
  onOpenChange,
  team,
  onSuccess,
}: TeamDialogProps) {
  const { t } = useTranslation();
  const isEditMode = !!team;

  // Form state
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");

  // Shared state
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const navigate = useNavigate();
  const initializeTeams = useTeamsStore((s) => s.initialize);
  const selectTeam = useTeamsStore((s) => s.selectTeam);
  const loadTeam = useCurrentTeamStore((s) => s.loadTeam);

  useDialogReset(open, () => {
    if (isEditMode) {
      setName(team.name);
      setDescription(team.description ?? "");
    } else {
      setName("");
      setDescription("");
    }
    setError(null);
    setIsLoading(false);
  });

  const handleClose = () => {
    onOpenChange(false);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    if (!name.trim()) {
      setError(t("Name is required"));
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      if (isEditMode) {
        const updatedTeam = await updateTeam(team.id, name.trim(), description.trim());
        await initializeTeams();
        await loadTeam(team.id);
        onSuccess?.(updatedTeam);
      } else {
        const newTeam = await createTeam(name.trim(), description.trim());
        await initializeTeams();
        selectTeam(newTeam.id);
        onSuccess?.(newTeam);
        void navigate({ to: "/teams/$id", params: { id: newTeam.id } });
      }
      handleClose();
    } catch (err: unknown) {
      void logError(`Failed to ${isEditMode ? "update" : "create"} team: ${err}`);
      setError(getErrorMessage(err, t(isEditMode ? "Error updating team" : "Error creating team")));
    } finally {
      setIsLoading(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>
              {isEditMode ? t("Edit team") : t("Create a team")}
            </DialogTitle>
            <DialogDescription>
              {isEditMode
                ? t("Edit the team information.")
                : t("Create a new team to organize your integrations and servers.")}
            </DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-4 py-4">
            <TeamFormFields
              name={name}
              setName={setName}
              description={description}
              setDescription={setDescription}
              isLoading={isLoading}
              autoFocus
            />
            {error && <p className="text-sm text-destructive">{error}</p>}
          </div>

          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              onClick={handleClose}
              disabled={isLoading}
            >
              {t("Cancel")}
            </Button>
            <Button type="submit" disabled={isLoading || !name.trim()}>
              {isLoading
                ? t(isEditMode ? "Saving..." : "Creating...")
                : t(isEditMode ? "Save" : "Create")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
