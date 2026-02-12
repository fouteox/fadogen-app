import { useState, useEffect } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { FileUp } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn, getErrorMessage } from "@/lib/utils";
import { createTeam, updateTeam, pickAndJoinTeamFromFile } from "@/lib/api";
import { useTeamsStore } from "@/stores/teams";
import { useCurrentTeamStore } from "@/stores/current-team";
import { isAppError, type Team } from "@/types";
import { TeamFormFields } from "./team-form-fields";

type AddStep = "choice" | "create" | "join";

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

  // Step for add mode wizard
  const [step, setStep] = useState<AddStep>("choice");

  // Form state
  const [name, setName] = useState("");
  const [description, setDescription] = useState("");
  const [repoUrl, setRepoUrl] = useState("");

  // Shared state
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const initializeTeams = useTeamsStore((s) => s.initialize);
  const joinTeam = useTeamsStore((s) => s.joinTeam);
  const loadTeam = useCurrentTeamStore((s) => s.loadTeam);

  // Reset form when dialog opens or team changes
  useEffect(() => {
    if (open) {
      if (isEditMode) {
        setName(team.name);
        setDescription(team.description ?? "");
      } else {
        setStep("choice");
        setName("");
        setDescription("");
        setRepoUrl("");
      }
      setError(null);
      setIsLoading(false);
    }
  }, [open, team, isEditMode]);

  const handleClose = () => {
    onOpenChange(false);
  };

  const handleBack = () => {
    setStep("choice");
    setError(null);
  };

  // === CREATE ===
  const handleCreateSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    if (!name.trim()) {
      setError(t("Name is required"));
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      const newTeam = await createTeam(name.trim(), description.trim() || null);
      await initializeTeams();
      onSuccess?.(newTeam);
      handleClose();
    } catch (err: unknown) {
      void logError(`Failed to create team: ${err}`);
      setError(getErrorMessage(err, t("Error creating team")));
    } finally {
      setIsLoading(false);
    }
  };

  // === EDIT ===
  const handleEditSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    if (!name.trim()) {
      setError(t("Name is required"));
      return;
    }

    if (!team) return;

    setIsLoading(true);
    setError(null);

    try {
      const updatedTeam = await updateTeam(team.id, name.trim(), description.trim() || null);
      await initializeTeams();
      await loadTeam(team.id);
      onSuccess?.(updatedTeam);
      handleClose();
    } catch (err: unknown) {
      void logError(`Failed to update team: ${err}`);
      setError(getErrorMessage(err, t("Error updating team")));
    } finally {
      setIsLoading(false);
    }
  };

  // === JOIN ===
  const handleJoinSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    const url = repoUrl.trim();
    if (!url) {
      setError(t("URL is required"));
      return;
    }

    if (!url.startsWith("https://github.com/")) {
      setError(t("URL must start with https://github.com/"));
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      const joinedTeam = await joinTeam(url);
      if (joinedTeam) {
        onSuccess?.(joinedTeam);
      }
      handleClose();
    } catch (err: unknown) {
      void logError(`Failed to join team: ${err}`);
      if (isAppError(err)) {
        switch (err.kind) {
          case "accessDenied":
            setError(t("You don't have access to this team."));
            break;
          case "teamAlreadyJoined":
            setError(t("You have already joined this team."));
            break;
          default:
            setError(getErrorMessage(err, t("Error connecting to team")));
        }
      } else {
        setError(t("Error connecting to team"));
      }
    } finally {
      setIsLoading(false);
    }
  };

  const handleImportFile = async () => {
    setIsLoading(true);
    setError(null);
    try {
      const importedTeam = await pickAndJoinTeamFromFile();
      if (importedTeam) {
        await initializeTeams();
        onSuccess?.(importedTeam);
        handleClose();
      }
    } catch (err: unknown) {
      void logError(`Failed to import team: ${err}`);
      if (isAppError(err)) {
        switch (err.kind) {
          case "accessDenied":
            setError(t("You don't have access to this team."));
            break;
          case "teamAlreadyJoined":
            setError(t("You have already joined this team."));
            break;
          default:
            setError(getErrorMessage(err, t("Error importing")));
        }
      } else {
        setError(t("Error importing"));
      }
    } finally {
      setIsLoading(false);
    }
  };

  // === EDIT MODE ===
  if (isEditMode) {
    return (
      <Dialog open={open} onOpenChange={handleClose}>
        <DialogContent showCloseButton={false}>
          <form onSubmit={handleEditSubmit}>
            <DialogHeader>
              <DialogTitle>{t("Edit team")}</DialogTitle>
              <DialogDescription>
                {t("Edit the team information.")}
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
                {isLoading ? t("Saving...") : t("Save")}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    );
  }

  // === ADD MODE ===
  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        {step === "choice" && (
          <>
            <DialogHeader>
              <DialogTitle>{t("Add a team")}</DialogTitle>
              <DialogDescription>
                {t("Create a new team or join an existing one.")}
              </DialogDescription>
            </DialogHeader>

            <div className="grid grid-cols-2 gap-4 py-4">
              <button
                type="button"
                onClick={() => setStep("create")}
                className={cn(
                  "flex flex-col items-center justify-center gap-1 p-6 rounded-lg border-2",
                  "hover:border-primary hover:bg-accent transition-colors",
                  "text-center cursor-pointer"
                )}
              >
                <p className="font-medium">{t("Create")}</p>
                <p className="text-sm text-muted-foreground">
                  {t("New team")}
                </p>
              </button>

              <button
                type="button"
                onClick={() => setStep("join")}
                className={cn(
                  "flex flex-col items-center justify-center gap-1 p-6 rounded-lg border-2",
                  "hover:border-primary hover:bg-accent transition-colors",
                  "text-center cursor-pointer"
                )}
              >
                <p className="font-medium">{t("Join")}</p>
                <p className="text-sm text-muted-foreground">
                  {t("Synced team")}
                </p>
              </button>
            </div>

            <DialogFooter>
              <Button variant="outline" type="button" onClick={handleClose}>
                {t("Cancel")}
              </Button>
            </DialogFooter>
          </>
        )}

        {step === "create" && (
          <form onSubmit={handleCreateSubmit}>
            <DialogHeader>
              <DialogTitle>{t("Create a team")}</DialogTitle>
              <DialogDescription>
                {t("Create a new team to organize your integrations and servers.")}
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
                onClick={handleBack}
                disabled={isLoading}
              >
                {t("Back")}
              </Button>
              <Button type="submit" disabled={isLoading || !name.trim()}>
                {isLoading ? t("Creating...") : t("Create")}
              </Button>
            </DialogFooter>
          </form>
        )}

        {step === "join" && (
          <form onSubmit={handleJoinSubmit}>
            <DialogHeader>
              <DialogTitle>{t("Join a team")}</DialogTitle>
              <DialogDescription>
                {t("Enter the GitHub repository URL containing the team configuration.")}
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-col gap-4 py-4">
              <div className="flex flex-col gap-2">
                <label htmlFor="repo-url" className="text-sm font-medium">
                  {t("GitHub repository URL")}{" "}
                  <span className="text-destructive">*</span>
                </label>
                <Input
                  id="repo-url"
                  value={repoUrl}
                  onChange={(e) => setRepoUrl(e.target.value)}
                  placeholder="https://github.com/organisation/team-config"
                  disabled={isLoading}
                  autoFocus
                />
                <p className="text-xs text-muted-foreground">
                  {t("The repository must contain a team.spin file at the root.")}
                </p>
              </div>

              <div className="flex items-center gap-4">
                <div className="flex-1 border-t" />
                <span className="text-xs text-muted-foreground">{t("or")}</span>
                <div className="flex-1 border-t" />
              </div>

              <Button
                type="button"
                variant="outline"
                onClick={handleImportFile}
                disabled={isLoading}
                className="w-full"
              >
                <FileUp className="size-4 mr-2" />
                {t("Import a .spin file")}
              </Button>

              {error && <p className="text-sm text-destructive">{error}</p>}
            </div>

            <DialogFooter>
              <Button
                variant="outline"
                type="button"
                onClick={handleBack}
                disabled={isLoading}
              >
                {t("Back")}
              </Button>
              <Button type="submit" disabled={isLoading || !repoUrl.trim()}>
                {isLoading ? t("Connecting...") : t("Join")}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
