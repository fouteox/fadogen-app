import { useState, useEffect } from "react";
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
import { cn } from "@/lib/utils";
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
      setError("Le nom est requis");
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
      console.error("Failed to create team:", err);
      if (isAppError(err)) {
        setError(err.message);
      } else {
        setError("Erreur lors de la création");
      }
    } finally {
      setIsLoading(false);
    }
  };

  // === EDIT ===
  const handleEditSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    if (!name.trim()) {
      setError("Le nom est requis");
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
      console.error("Failed to update team:", err);
      if (isAppError(err)) {
        setError(err.message);
      } else {
        setError("Erreur lors de la mise à jour");
      }
    } finally {
      setIsLoading(false);
    }
  };

  // === JOIN ===
  const handleJoinSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    const url = repoUrl.trim();
    if (!url) {
      setError("L'URL est requise");
      return;
    }

    if (!url.startsWith("https://github.com/")) {
      setError("L'URL doit commencer par https://github.com/");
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
      console.error("Failed to join team:", err);
      if (isAppError(err)) {
        switch (err.kind) {
          case "accessDenied":
            setError("Vous n'avez pas accès à cette équipe.");
            break;
          case "teamAlreadyJoined":
            setError("Vous avez déjà rejoint cette équipe.");
            break;
          default:
            setError(err.message);
        }
      } else {
        setError("Erreur lors de la connexion à l'équipe");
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
      console.error("Failed to import team:", err);
      if (isAppError(err)) {
        switch (err.kind) {
          case "accessDenied":
            setError("Vous n'avez pas accès à cette équipe.");
            break;
          case "teamAlreadyJoined":
            setError("Vous avez déjà rejoint cette équipe.");
            break;
          default:
            setError(err.message);
        }
      } else {
        setError("Erreur lors de l'import");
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
              <DialogTitle>Modifier l'équipe</DialogTitle>
              <DialogDescription>
                Modifiez les informations de l'équipe.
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
                Annuler
              </Button>
              <Button type="submit" disabled={isLoading || !name.trim()}>
                {isLoading ? "Enregistrement..." : "Enregistrer"}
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
              <DialogTitle>Ajouter une équipe</DialogTitle>
              <DialogDescription>
                Créez une nouvelle équipe ou rejoignez une équipe existante.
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
                <p className="font-medium">Créer</p>
                <p className="text-sm text-muted-foreground">
                  Nouvelle équipe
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
                <p className="font-medium">Rejoindre</p>
                <p className="text-sm text-muted-foreground">
                  Équipe synchronisée
                </p>
              </button>
            </div>

            <DialogFooter>
              <Button variant="outline" type="button" onClick={handleClose}>
                Annuler
              </Button>
            </DialogFooter>
          </>
        )}

        {step === "create" && (
          <form onSubmit={handleCreateSubmit}>
            <DialogHeader>
              <DialogTitle>Créer une équipe</DialogTitle>
              <DialogDescription>
                Créez une nouvelle équipe pour organiser vos intégrations et
                serveurs.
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
                Précédent
              </Button>
              <Button type="submit" disabled={isLoading || !name.trim()}>
                {isLoading ? "Création..." : "Créer"}
              </Button>
            </DialogFooter>
          </form>
        )}

        {step === "join" && (
          <form onSubmit={handleJoinSubmit}>
            <DialogHeader>
              <DialogTitle>Rejoindre une équipe</DialogTitle>
              <DialogDescription>
                Entrez l'URL du dépôt GitHub contenant la configuration de
                l'équipe.
              </DialogDescription>
            </DialogHeader>

            <div className="flex flex-col gap-4 py-4">
              <div className="flex flex-col gap-2">
                <label htmlFor="repo-url" className="text-sm font-medium">
                  URL du dépôt GitHub{" "}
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
                  Le dépôt doit contenir un fichier team.spin à la racine.
                </p>
              </div>

              <div className="flex items-center gap-4">
                <div className="flex-1 border-t" />
                <span className="text-xs text-muted-foreground">ou</span>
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
                Importer un fichier .spin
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
                Précédent
              </Button>
              <Button type="submit" disabled={isLoading || !repoUrl.trim()}>
                {isLoading ? "Connexion..." : "Rejoindre"}
              </Button>
            </DialogFooter>
          </form>
        )}
      </DialogContent>
    </Dialog>
  );
}
