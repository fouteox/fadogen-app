import { useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { truncatePublicKey } from "@/lib/avatar-utils";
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

  const handleClose = (isOpen: boolean) => {
    if (!isOpen) {
      setError(null);
      setIsLoading(false);
      onOpenChange(false);
    }
  };

  const handleConfirm = async () => {
    if (!member) return;

    setIsLoading(true);
    setError(null);

    try {
      await removeMember(member.publicKey);
      handleClose(false);
    } catch (err: unknown) {
      void logError(`Failed to remove member: ${err}`);
      if (isAppError(err)) {
        switch (err.kind) {
          case "notAdmin":
            setError(t("You must be an admin to remove members."));
            break;
          case "cannotRemoveSelf":
            setError(t("You cannot remove yourself from the team."));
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

  const truncatedKey = truncatePublicKey(member.publicKey);

  return (
    <ConfirmDeleteDialog
      open={open}
      onOpenChange={handleClose}
      title={t("Remove member")}
      description={t("Are you sure you want to remove this member from the team?")}
      isLoading={isLoading}
      error={error ?? undefined}
      onConfirm={handleConfirm}
    >
      <div className="p-4 rounded-lg bg-muted">
        <p className="text-sm font-medium mb-1">{t("Public key")}</p>
        <p className="font-mono text-xs text-muted-foreground">{truncatedKey}</p>
      </div>
    </ConfirmDeleteDialog>
  );
}
