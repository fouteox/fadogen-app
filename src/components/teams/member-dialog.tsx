import { useRef, useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm } from "@/hooks/form";
import {
  memberFormOpts,
  memberSchema,
  useTeamErrorTranslator,
} from "@/lib/schemas/team";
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
import { useTeamsStore } from "@/stores/teams";
import { isAppError, type TeamMember } from "@/types";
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
  const translateErrors = useTeamErrorTranslator();
  const originalPublicKeyRef = useRef(member.publicKey);
  const [serverError, setServerError] = useState<string | null>(null);

  const updateMember = useTeamsStore((s) => s.updateMember);

  const form = useAppForm({
    ...memberFormOpts,
    validators: {
      onSubmit: memberSchema,
    },
    onSubmit: async ({ value }) => {
      setServerError(null);
      try {
        await updateMember(
          originalPublicKeyRef.current,
          member.publicKey,
          value.name.trim(),
          value.role,
        );
        onSuccess?.();
        onOpenChange(false);
      } catch (err: unknown) {
        void logError(`Failed to update member: ${err}`);
        if (isAppError(err)) {
          switch (err.kind) {
            case "memberNotFound":
              setServerError(t("Member not found."));
              break;
            case "notAdmin":
              setServerError(t("You must be an admin to edit members."));
              break;
            default:
              setServerError(getErrorMessage(err, t("Error updating member")));
          }
        } else {
          setServerError(t("Error updating member"));
        }
      }
    },
  });

  useDialogReset(open, () => {
    originalPublicKeyRef.current = member.publicKey;
    setServerError(null);
    form.reset({
      name: member.name,
      role: member.role,
    });
  });

  return (
    <Dialog open={open} onOpenChange={() => onOpenChange(false)}>
      <DialogContent showCloseButton={false}>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            form.handleSubmit();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("Edit member")}</DialogTitle>
            <DialogDescription>
              {t("Edit the member information.")}
            </DialogDescription>
          </DialogHeader>

          <div className="flex flex-col gap-4 py-4">
            <form.AppField
              name="name"
              children={(field) => (
                <field.TextField
                  label={t("Name")}
                  placeholder="John Doe"
                  translateErrors={translateErrors}
                />
              )}
            />

            <form.Field
              name="role"
              children={(field) => (
                <RoleSelector
                  value={field.state.value}
                  onChange={field.handleChange}
                />
              )}
            />

            {serverError && (
              <p className="text-sm text-destructive">{serverError}</p>
            )}
          </div>

          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              onClick={() => onOpenChange(false)}
            >
              {t("Cancel")}
            </Button>
            <form.Subscribe
              selector={(s) => [s.canSubmit, s.isSubmitting]}
              children={([canSubmit, isSubmitting]) => (
                <Button
                  type="submit"
                  disabled={!canSubmit || (isSubmitting as boolean)}
                >
                  {isSubmitting ? t("Saving...") : t("Save")}
                </Button>
              )}
            />
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
