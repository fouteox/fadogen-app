import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useState } from "react";
import { error as logError } from "@tauri-apps/plugin-log";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm, useErrorTranslator } from "@/hooks/form";
import { teamFormOpts, teamSchema } from "@/lib/schemas/team";
import { getErrorMessage } from "@/lib/utils";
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
import { useCreateTeam, useUpdateTeam, useSelectTeam } from "@/hooks/queries/use-teams";
import type { Team } from "@/types";

interface TeamDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  team?: Team; // undefined = mode add, defined = mode edit
  onSuccess?: (team: Team) => void;
}

export function TeamDialog({ open, onOpenChange, team, onSuccess }: TeamDialogProps) {
  const { t } = useTranslation();
  const isEditMode = !!team;
  const translateErrors = useErrorTranslator();
  const [serverError, setServerError] = useState<string | null>(null);

  const navigate = useNavigate();
  const createTeam = useCreateTeam();
  const updateTeam = useUpdateTeam();
  const selectTeam = useSelectTeam();

  const submitLabel = isEditMode ? t("Save") : t("Create");
  const submittingLabel = isEditMode ? t("Saving...") : t("Creating...");

  const form = useAppForm({
    ...teamFormOpts,
    validators: {
      onSubmit: teamSchema,
    },
    onSubmit: async ({ value }) => {
      setServerError(null);
      try {
        if (isEditMode) {
          const updatedTeam = await updateTeam.mutateAsync({
            id: team.id,
            name: value.name.trim(),
            description: value.description.trim(),
          });
          onSuccess?.(updatedTeam);
        } else {
          const newTeam = await createTeam.mutateAsync({
            name: value.name.trim(),
            description: value.description.trim(),
          });
          selectTeam.mutate(newTeam.id);
          onSuccess?.(newTeam);
          void navigate({ to: "/teams/$id", params: { id: newTeam.id } });
        }
        onOpenChange(false);
      } catch (err: unknown) {
        void logError(`Failed to ${isEditMode ? "update" : "create"} team: ${err}`);
        setServerError(
          getErrorMessage(err, isEditMode ? t("Error updating team") : t("Error creating team")),
        );
      }
    },
  });

  useDialogReset(open, () => {
    setServerError(null);
    form.reset({
      name: isEditMode ? team.name : "",
      description: isEditMode ? (team.description ?? "") : "",
    });
  });

  const busy = createTeam.isPending || updateTeam.isPending;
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
            <DialogTitle>{isEditMode ? t("Edit team") : t("Create a team")}</DialogTitle>
            <DialogDescription>
              {isEditMode
                ? t("Edit the team information.")
                : t("Create a new team to organize your integrations and servers.")}
            </DialogDescription>
          </DialogHeader>

          <fieldset disabled={busy} className="flex min-w-0 flex-col gap-4 py-4">
            <form.AppField
              name="name"
              children={(field) => (
                <field.TextField
                  label={t("Name")}
                  placeholder={t("My team")}
                  translateErrors={translateErrors}
                />
              )}
            />

            <form.AppField
              name="description"
              children={(field) => (
                <field.TextField label={t("Description")} placeholder={t("Optional description")} />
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
                  {isSubmitting ? submittingLabel : submitLabel}
                </Button>
              )}
            />
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
