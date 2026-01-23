import { useState } from "react";
import { AlertTriangle } from "lucide-react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useCurrentTeamStore } from "@/stores/current-team";
import { isAppError, type TeamMember } from "@/types";

interface RemoveMemberDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  member: TeamMember | null;
}

export function RemoveMemberDialog({
  open,
  onOpenChange,
  member,
}: RemoveMemberDialogProps) {
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const removeMember = useCurrentTeamStore((s) => s.removeMember);

  const handleClose = () => {
    setError(null);
    setIsLoading(false);
    onOpenChange(false);
  };

  const handleConfirm = async () => {
    if (!member) return;

    setIsLoading(true);
    setError(null);

    try {
      await removeMember(member.publicKey);
      handleClose();
    } catch (err: unknown) {
      console.error("Failed to remove member:", err);
      if (isAppError(err)) {
        switch (err.kind) {
          case "notAdmin":
            setError("Vous devez être admin pour retirer des membres.");
            break;
          default:
            setError(err.message);
        }
      } else {
        setError("Erreur lors du retrait du membre");
      }
    } finally {
      setIsLoading(false);
    }
  };

  if (!member) return null;

  const truncatedKey = `${member.publicKey.slice(0, 12)}...${member.publicKey.slice(-8)}`;

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <AlertTriangle className="size-5 text-destructive" />
            Retirer le membre
          </DialogTitle>
          <DialogDescription>
            Êtes-vous sûr de vouloir retirer ce membre de l'équipe ?
          </DialogDescription>
        </DialogHeader>

        <div className="py-4">
          <div className="p-4 rounded-lg bg-muted">
            <p className="text-sm font-medium mb-1">Clé publique</p>
            <p className="font-mono text-xs text-muted-foreground">
              {truncatedKey}
            </p>
          </div>

          {error && (
            <p className="mt-4 text-sm text-destructive">{error}</p>
          )}
        </div>

        <DialogFooter>
          <Button
            variant="outline"
            onClick={handleClose}
            disabled={isLoading}
          >
            Annuler
          </Button>
          <Button
            variant="destructive"
            onClick={handleConfirm}
            disabled={isLoading}
          >
            {isLoading ? "Suppression..." : "Retirer"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
