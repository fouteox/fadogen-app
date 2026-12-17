import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useTranslation } from "react-i18next";
import { useDeleteServer } from "@/hooks/queries/use-servers";
import { getErrorMessage } from "@/lib/utils";
import type { Server } from "@/types";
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
  const close = useGuardedDialogClose(isDeleting, onOpenChange);
  useDialogReset(open, () => deleteMutation.reset());
  const error = deleteMutation.error
    ? getErrorMessage(deleteMutation.error, t("Error deleting server"))
    : null;
  const isManaged = server.provider !== null && !!server.providerServerId;

  function handleDelete() {
    deleteMutation.mutate(server.id, {
      onSuccess: () => {
        onOpenChange(false);
        onSuccess();
      },
    });
  }

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Delete server")}</DialogTitle>
          <DialogDescription>
            {t('Are you sure you want to delete "{{name}}"?', { name: server.name })}
          </DialogDescription>
        </DialogHeader>

        {isManaged && (
          <p className="text-sm text-warning">
            {t("This server is managed by a cloud provider and will also be deleted there.")}
          </p>
        )}

        <FormError message={error} />

        <DialogFooter>
          <Button variant="outline" type="button" onClick={close} disabled={isDeleting}>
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
