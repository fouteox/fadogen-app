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
import { Input } from "@/components/ui/input";
import { getErrorMessage } from "@/lib/utils";
import { useCurrentTeamStore } from "@/stores/current-team";
import { isAppError, type TeamMember, type TeamRole } from "@/types";
import { RoleSelector } from "./role-selector";

interface MemberDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  member: TeamMember;
  onSuccess?: () => void;
}

export function MemberDialog({
  open,
  onOpenChange,
  member,
  onSuccess,
}: MemberDialogProps) {
  const { t } = useTranslation();

  // Form state
  const [name, setName] = useState("");
  const [role, setRole] = useState<TeamRole>("member");
  const [isLoading, setIsLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [originalPublicKey, setOriginalPublicKey] = useState("");

  const updateMember = useCurrentTeamStore((s) => s.updateMember);

  useDialogReset(open, () => {
    setOriginalPublicKey(member.publicKey);
    setName(member.name);
    setRole(member.role);
    setError(null);
    setIsLoading(false);
  });

  const handleClose = () => {
    onOpenChange(false);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();

    const memberName = name.trim();
    if (!memberName) {
      setError(t("Name is required"));
      return;
    }

    setIsLoading(true);
    setError(null);

    try {
      await updateMember(originalPublicKey, member.publicKey, memberName, role);
      onSuccess?.();
      handleClose();
    } catch (err: unknown) {
      void logError(`Failed to update member: ${err}`);
      if (isAppError(err)) {
        switch (err.kind) {
          case "memberNotFound":
            setError(t("Member not found."));
            break;
          case "notAdmin":
            setError(t("You must be an admin to edit members."));
            break;
          default:
            setError(getErrorMessage(err, t("Error updating member")));
        }
      } else {
        setError(t("Error updating member"));
      }
    } finally {
      setIsLoading(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>{t("Edit member")}</DialogTitle>
            <DialogDescription>
              {t("Edit the member information.")}
            </DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-4 py-4">
            <div className="flex flex-col gap-2">
              <label htmlFor="member-name" className="text-sm font-medium">
                {t("Name")} <span className="text-destructive">*</span>
              </label>
              <Input
                id="member-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="John Doe"
                disabled={isLoading}
                autoFocus
              />
              <p className="text-xs text-muted-foreground">
                {t("A name to easily identify this member")}
              </p>
            </div>

            <div className="flex flex-col gap-2">
              <label className="text-sm font-medium">
                {t("Public key")}
              </label>
              <p className="font-mono text-xs text-muted-foreground break-all rounded-md border px-3 py-2 bg-muted/50">
                {member.publicKey}
              </p>
            </div>

            <RoleSelector
              value={role}
              onChange={setRole}
              disabled={isLoading}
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
