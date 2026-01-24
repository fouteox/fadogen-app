import { useState } from "react";
import { useTranslation } from "react-i18next";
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
import { getErrorMessage } from "@/lib/utils";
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
  const { t } = useTranslation();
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
            setError(t("You must be an admin to remove members."));
            break;
          default:
            setError(getErrorMessage(err, t("Error removing member")));
        }
      } else {
        setError(t("Error removing member"));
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
            {t("Remove member")}
          </DialogTitle>
          <DialogDescription>
            {t("Are you sure you want to remove this member from the team?")}
          </DialogDescription>
        </DialogHeader>

        <div className="py-4">
          <div className="p-4 rounded-lg bg-muted">
            <p className="text-sm font-medium mb-1">{t("Public key")}</p>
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
            {t("Cancel")}
          </Button>
          <Button
            variant="destructive"
            onClick={handleConfirm}
            disabled={isLoading}
          >
            {isLoading ? t("Removing...") : t("Remove")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
