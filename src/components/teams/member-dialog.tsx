import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm, useErrorTranslator } from "@/hooks/form";
import { memberFormOpts, memberSchema } from "@/lib/schemas/team";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { getErrorMessage } from "@/lib/utils";
import { useUpdateMember } from "@/hooks/queries/use-teams";
import { isAppError, type TeamMember } from "@/types";
import { RoleSelector } from "./role-selector";

interface MemberDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  member: TeamMember;
  teamId: string;
  onSuccess?: () => void;
}

export function MemberDialog({ open, onOpenChange, member, teamId, onSuccess }: MemberDialogProps) {
  const { t } = useTranslation();
  const translateErrors = useErrorTranslator();
  const [serverError, setServerError] = useState<string | null>(null);

  const updateMember = useUpdateMember();

  const form = useAppForm({
    ...memberFormOpts,
    validators: {
      onSubmit: memberSchema,
    },
    onSubmit: async ({ value }) => {
      setServerError(null);
      try {
        await updateMember.mutateAsync({
          teamId,
          publicKey: member.publicKey,
          name: value.name.trim(),
          role: value.role,
        });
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
    setServerError(null);
    form.reset({
      name: member.name,
      role: member.role,
    });
  });

  const busy = updateMember.isPending;
  const close = useGuardedDialogClose(busy, onOpenChange);
  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent showCloseButton={false}>
        <form
          onSubmit={(e) => {
            e.preventDefault();
            form.handleSubmit();
          }}
        >
          <DialogHeader>
            <DialogTitle>{t("Edit member")}</DialogTitle>
            <DialogDescription>{t("Edit the member information.")}</DialogDescription>
          </DialogHeader>

          <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4 py-4">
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
                  disabled={busy}
                  value={field.state.value}
                  onChange={field.handleChange}
                />
              )}
            />

            <FormError message={serverError} />
          </fieldset>

          <DialogFooter>
            <Button variant="outline" type="button" disabled={busy} onClick={close}>
              {t("Cancel")}
            </Button>
            <form.Subscribe
              selector={(s) => ({ canSubmit: s.canSubmit, isSubmitting: s.isSubmitting })}
              children={({ canSubmit, isSubmitting }) => (
                <Button type="submit" disabled={!canSubmit || isSubmitting}>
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
