import { useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { getErrorMessage } from "@/lib/utils";
import { useRemoveMember } from "@/hooks/queries/use-teams";
import { isAppError, type TeamMember } from "@/types";

interface RemoveMemberDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  member: TeamMember | null;
  teamId: string;
}

export function RemoveMemberDialog({
  open,
  onOpenChange,
  member,
  teamId,
}: RemoveMemberDialogProps) {
  const { t } = useTranslation();
  const [error, setError] = useState<string | null>(null);

  const removeMember = useRemoveMember();

  const handleClose = (isOpen: boolean) => {
    if (!isOpen) {
      setError(null);
      onOpenChange(false);
    }
  };

  const handleConfirm = async () => {
    if (!member) return;

    setError(null);

    try {
      await removeMember.mutateAsync({ teamId, publicKey: member.publicKey });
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
    }
  };

  if (!member) return null;

  return (
    <ConfirmDeleteDialog
      open={open}
      onOpenChange={handleClose}
      title={t("Remove member")}
      description={t("Are you sure you want to remove {{name}} from the team?", {
        name: member.name,
      })}
      isLoading={removeMember.isPending}
      error={error ?? undefined}
      onConfirm={handleConfirm}
    />
  );
}
