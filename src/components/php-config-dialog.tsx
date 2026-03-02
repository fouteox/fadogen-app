import { useState } from "react";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useTranslation } from "react-i18next";
import { useMutation, useQueryClient } from "@tanstack/react-query";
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
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useDialogReset } from "@/hooks/use-dialog-reset";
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

export function PhpConfigDialog({
  open,
  onOpenChange,
  version,
  initialConfig,
}: PhpConfigDialogProps) {
  const { t } = useTranslation();
  const queryClient = useQueryClient();
  const [uploadSize, setUploadSize] = useState<string>(initialConfig.uploadMaxFilesize.toString());
  const [memoryLimit, setMemoryLimit] = useState<string>(initialConfig.memoryLimit.toString());
  const [validationError, setValidationError] = useState<string | null>(null);

  const saveMutation = useMutation({
    mutationFn: (config: PhpConfig) => updatePhpConfig(version, config),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: [...phpKeys.all, "config", version] });
      onOpenChange(false);
    },
  });

  useDialogReset(open, () => {
    setUploadSize(initialConfig.uploadMaxFilesize.toString());
    setMemoryLimit(initialConfig.memoryLimit.toString());
    setValidationError(null);
    saveMutation.reset();
  });

  const handleClose = useGuardedDialogClose(saveMutation.isPending, onOpenChange);

  const handleSave = () => {
    const upload = parseInt(uploadSize, 10);
    const memory = parseInt(memoryLimit, 10);
    const rangeError = t("Value must be between 1 and 8192 MB");

    if (isNaN(upload) || upload < 1 || upload > 8192) {
      setValidationError(rangeError);
      return;
    }
    if (isNaN(memory) || memory < 1 || memory > 8192) {
      setValidationError(rangeError);
      return;
    }

    setValidationError(null);
    saveMutation.mutate({ uploadMaxFilesize: upload, memoryLimit: memory });
  };

  const handleOpenConfigDir = () => {
    openPhpConfigDir(version).catch((e) => {
      toast.error(getErrorMessage(e, t("Failed to open config folder")));
    });
  };

  const uploadNum = parseInt(uploadSize, 10);
  const memoryNum = parseInt(memoryLimit, 10);
  const showWarning = !isNaN(uploadNum) && !isNaN(memoryNum) && memoryNum < uploadNum;

  const error =
    validationError ??
    (saveMutation.error ? getErrorMessage(saveMutation.error, t("Failed to save")) : null);

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false} className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle className="flex items-center gap-2">
            <Settings className="size-5" />
            {t("PHP {{version}} Configuration", { version })}
          </DialogTitle>
          <DialogDescription>
            {t("Configure PHP runtime limits for this version.")}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="upload-size">{t("Max Upload Size (MB)")}</Label>
            <Input
              id="upload-size"
              type="number"
              min={1}
              max={8192}
              value={uploadSize}
              onChange={(e) => setUploadSize(e.target.value)}
              disabled={saveMutation.isPending}
            />
          </div>

          <div className="space-y-2">
            <Label htmlFor="memory-limit">{t("Memory Limit (MB)")}</Label>
            <Input
              id="memory-limit"
              type="number"
              min={1}
              max={8192}
              value={memoryLimit}
              onChange={(e) => setMemoryLimit(e.target.value)}
              disabled={saveMutation.isPending}
            />
          </div>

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
            onClick={handleOpenConfigDir}
            disabled={saveMutation.isPending}
            className="gap-2"
          >
            <FolderOpen className="size-4" />
            {t("Open Config Folder")}
          </Button>
          <div className="flex-1" />
          <Button variant="outline" onClick={handleClose} disabled={saveMutation.isPending}>
            {t("Cancel")}
          </Button>
          <Button onClick={handleSave} disabled={saveMutation.isPending}>
            {saveMutation.isPending ? t("Saving...") : t("Save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
