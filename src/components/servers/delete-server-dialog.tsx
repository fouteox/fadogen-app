import { useTranslation } from "react-i18next";
import { useDeleteServer } from "@/hooks/queries/use-servers";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/types";
import { CUSTOM_PROVIDER } from "@/types";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";

interface DeleteServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  server: Server;
  onSuccess: () => void;
}

export function DeleteServerDialog({
  open,
  onOpenChange,
  server,
  onSuccess,
}: DeleteServerDialogProps) {
  const { t } = useTranslation();
  const deleteMutation = useDeleteServer();

  const isDeleting = deleteMutation.isPending;
  const error = deleteMutation.error
    ? getErrorMessage(deleteMutation.error, t("Error deleting server"))
    : null;
  const isManaged = server.provider !== CUSTOM_PROVIDER && !!server.providerServerId;

  function handleDelete() {
    deleteMutation.mutate(server.id, {
      onSuccess: () => {
        onOpenChange(false);
        onSuccess();
      },
    });
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Delete server")}</DialogTitle>
          <DialogDescription>
            {t('Are you sure you want to delete "{{name}}"?', { name: server.name })}
          </DialogDescription>
        </DialogHeader>

        {isManaged && (
          <p className="text-sm text-amber-600 dark:text-amber-400">
            {t("This server is managed by a cloud provider and will also be deleted there.")}
          </p>
        )}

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
          <Button variant="destructive" onClick={handleDelete} disabled={isDeleting}>
            {isDeleting ? t("Deleting...") : t("Delete")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
