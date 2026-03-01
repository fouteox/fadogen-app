import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useDeleteIntegration } from "@/hooks/queries/use-integrations";
import { useServersForIntegration } from "@/hooks/queries/use-servers";
import { getErrorMessage } from "@/lib/utils";
import type { ServerStrategy } from "@/types";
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

interface DeleteIntegrationDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  integrationName: string;
  integrationId: string;
  onSuccess: () => void;
}

export function DeleteIntegrationDialog({
  open,
  onOpenChange,
  integrationName,
  integrationId,
  onSuccess,
}: DeleteIntegrationDialogProps) {
  const { t } = useTranslation();
  const deleteIntegration = useDeleteIntegration();
  const { data: linkedServers = [], isLoading: isLoadingServers } = useServersForIntegration(
    open ? integrationId : "",
  );

  useDialogReset(open, () => {
    deleteIntegration.reset();
  });

  const isDeleting = deleteIntegration.isPending;
  const error = deleteIntegration.error
    ? getErrorMessage(deleteIntegration.error, t("Error deleting integration"))
    : null;

  function handleDelete(strategy: ServerStrategy) {
    deleteIntegration.mutate(
      { integrationId, serverStrategy: strategy },
      {
        onSuccess: () => {
          onOpenChange(false);
          onSuccess();
        },
      },
    );
  }

  const hasServers = linkedServers.length > 0;

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Delete integration")}</DialogTitle>
          <DialogDescription>
            {isLoadingServers
              ? t("Checking for linked servers...")
              : hasServers
                ? t(
                    "The {{name}} integration has {{count}} linked server(s). What would you like to do?",
                    { name: integrationName, count: linkedServers.length },
                  )
                : t("Are you sure you want to remove the {{name}} integration?", {
                    name: integrationName,
                  })}
          </DialogDescription>
        </DialogHeader>

        <FormError message={error} />

        {!isLoadingServers &&
          (hasServers ? (
            <div className="flex flex-col gap-2">
              <Button
                variant="destructive"
                onClick={() => handleDelete("delete")}
                disabled={isDeleting}
              >
                {t("Delete integration and servers")}
              </Button>
              <Button
                variant="outline"
                onClick={() => handleDelete("detach")}
                disabled={isDeleting}
              >
                {t("Delete integration, keep servers")}
              </Button>
              <Button variant="ghost" onClick={() => onOpenChange(false)} disabled={isDeleting}>
                {t("Cancel")}
              </Button>
            </div>
          ) : (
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
                onClick={() => handleDelete("none")}
                disabled={isDeleting}
              >
                {isDeleting ? t("Deleting...") : t("Delete")}
              </Button>
            </DialogFooter>
          ))}
      </DialogContent>
    </Dialog>
  );
}
