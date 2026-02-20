import { useState } from "react";
import { useTranslation } from "react-i18next";
import { error as logError } from "@tauri-apps/plugin-log";
import { deleteIntegration } from "@/lib/api";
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

interface DeleteIntegrationDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  integrationName: string;
  integrationId: string;
  teamId: string;
  onSuccess: () => void;
}

export function DeleteIntegrationDialog({
  open,
  onOpenChange,
  integrationName,
  integrationId,
  teamId,
  onSuccess,
}: DeleteIntegrationDialogProps) {
  const { t } = useTranslation();
  const [isDeleting, setIsDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function handleDelete() {
    setIsDeleting(true);
    setError(null);
    try {
      await deleteIntegration(teamId, integrationId);
      onOpenChange(false);
      onSuccess();
    } catch (err: unknown) {
      void logError(`Failed to delete integration: ${err}`);
      setError(getErrorMessage(err, t("Error deleting integration")));
    } finally {
      setIsDeleting(false);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Delete integration")}</DialogTitle>
          <DialogDescription>
            {t("Are you sure you want to remove the {{name}} integration?", { name: integrationName })}
          </DialogDescription>
        </DialogHeader>

        {error && <p className="text-sm text-destructive">{error}</p>}

        <DialogFooter>
          <Button
            variant="outline"
            type="button"
            onClick={() => onOpenChange(false)}
            disabled={isDeleting}
          >
            {t("Cancel")}
          </Button>
          <Button
            variant="destructive"
            onClick={handleDelete}
            disabled={isDeleting}
          >
            {isDeleting ? t("Deleting...") : t("Delete")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
