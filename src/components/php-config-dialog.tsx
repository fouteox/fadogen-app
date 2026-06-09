import { useStore } from "@tanstack/react-form";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useTranslation } from "react-i18next";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { z } from "zod/v4";
import { toast } from "sonner";
import { AlertTriangle, FolderOpen, Settings } from "lucide-react";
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
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm, useErrorTranslator } from "@/hooks/form";
import { updatePhpConfig, openPhpConfigDir } from "@/lib/api";
import { getErrorMessage } from "@/lib/utils";
import { phpKeys } from "@/lib/query-keys";
import type { PhpConfig } from "@/types";

interface PhpConfigDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  version: string;
  initialConfig: PhpConfig;
}

const phpLimit = z.string().refine((s) => {
  const n = parseInt(s, 10);
  return !Number.isNaN(n) && n >= 1 && n <= 8192;
}, "phpLimitRange");

const phpConfigSchema = z.object({ uploadSize: phpLimit, memoryLimit: phpLimit });

export function PhpConfigDialog({
  open,
  onOpenChange,
  version,
  initialConfig,
}: PhpConfigDialogProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const translateErrors = useErrorTranslator();

  const saveMutation = useMutation({
    mutationFn: (config: PhpConfig) => updatePhpConfig(version, config),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: [...phpKeys.all, "config", version] });
      onOpenChange(false);
    },
  });

  const form = useAppForm({
    defaultValues: {
      uploadSize: initialConfig.uploadMaxFilesize.toString(),
      memoryLimit: initialConfig.memoryLimit.toString(),
    },
    validators: { onChange: phpConfigSchema },
    onSubmit: async ({ value }) => {
      try {
        await saveMutation.mutateAsync({
          uploadMaxFilesize: parseInt(value.uploadSize, 10),
          memoryLimit: parseInt(value.memoryLimit, 10),
        });
      } catch {
        // Surfaced via saveMutation.error below.
      }
    },
  });

  useDialogReset(open, () => {
    form.reset({
      uploadSize: initialConfig.uploadMaxFilesize.toString(),
      memoryLimit: initialConfig.memoryLimit.toString(),
    });
    saveMutation.reset();
  });

  const handleClose = useGuardedDialogClose(saveMutation.isPending, onOpenChange);

  const handleOpenConfigDir = () => {
    openPhpConfigDir(version).catch((e) => {
      toast.error(getErrorMessage(e, t("Failed to open config folder")));
    });
  };

  const uploadNum = parseInt(
    useStore(form.store, (s) => s.values.uploadSize),
    10,
  );
  const memoryNum = parseInt(
    useStore(form.store, (s) => s.values.memoryLimit),
    10,
  );
  const showWarning = !Number.isNaN(uploadNum) && !Number.isNaN(memoryNum) && memoryNum < uploadNum;

  const error = saveMutation.error
    ? getErrorMessage(saveMutation.error, t("Failed to save"))
    : null;

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false} className="sm:max-w-lg">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            form.handleSubmit();
          }}
        >
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2">
              <Settings className="size-5" />
              {t("PHP {{version}} Configuration", { version })}
            </DialogTitle>
            <DialogDescription>
              {t("Configure PHP runtime limits for this version.")}
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-4 py-4">
            <form.AppField
              name="uploadSize"
              children={(field) => (
                <field.TextField
                  label={t("Max Upload Size (MB)")}
                  type="number"
                  min={1}
                  max={8192}
                  translateErrors={translateErrors}
                />
              )}
            />

            <form.AppField
              name="memoryLimit"
              children={(field) => (
                <field.TextField
                  label={t("Memory Limit (MB)")}
                  type="number"
                  min={1}
                  max={8192}
                  translateErrors={translateErrors}
                />
              )}
            />

            {showWarning && (
              <div className="flex items-start gap-2 rounded-md bg-warning/10 p-3 text-sm text-warning">
                <AlertTriangle className="size-4 shrink-0 mt-0.5" />
                <span>
                  {t(
                    "Memory limit is lower than upload size. This may cause issues with large file uploads.",
                  )}
                </span>
              </div>
            )}

            <FormError message={error} />
          </div>

          <DialogFooter className="flex-col gap-2 sm:flex-row">
            <Button
              variant="outline"
              type="button"
              onClick={handleOpenConfigDir}
              disabled={saveMutation.isPending}
              className="gap-2"
            >
              <FolderOpen className="size-4" />
              {t("Open Config Folder")}
            </Button>
            <div className="flex-1" />
            <Button
              variant="outline"
              type="button"
              onClick={() => handleClose()}
              disabled={saveMutation.isPending}
            >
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
