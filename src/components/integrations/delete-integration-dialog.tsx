import { useRef } from "react";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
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
  const servers = useServersForIntegration(open ? integrationId : "");
  const cancel = useRef<HTMLButtonElement>(null);

  useDialogReset(open, () => {
    deleteIntegration.reset();
  });

  const isDeleting = deleteIntegration.isPending;
  const close = useGuardedDialogClose(isDeleting, onOpenChange);
  const checking = servers.isPending || servers.isFetching;
  const error = servers.isError
    ? getErrorMessage(servers.error, t("Could not check linked servers."))
    : deleteIntegration.error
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

  const linkedServers = servers.data ?? [];
  const hasServers = linkedServers.length > 0;
  const tunneled = linkedServers.some((server) => server.tunnel?.integrationId === integrationId);
  const ready = servers.isSuccess && !checking;

  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent showCloseButton={false} initialFocus={cancel}>
        <DialogHeader>
          <DialogTitle>{t("Delete integration")}</DialogTitle>
          <DialogDescription>
            {checking
              ? t("Checking for linked servers...")
              : servers.isError
                ? integrationName
                : tunneled
                  ? t(
                      "The {{name}} integration manages the tunnel these servers are reached through. Delete them first.",
                      { name: integrationName },
                    )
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

        {ready && hasServers && (
          <ul className="max-h-36 space-y-1 overflow-y-auto rounded-md bg-muted p-3 font-mono text-xs">
            {linkedServers.map((server) => (
              <li key={server.id} className="[overflow-wrap:anywhere]">
                {server.name}
              </li>
            ))}
          </ul>
        )}
        <FormError message={error} />
        <DialogFooter className={ready && hasServers ? "sm:flex-col" : undefined}>
          <Button ref={cancel} variant="outline" onClick={close} disabled={isDeleting}>
            {t("Cancel")}
          </Button>
          {servers.isError && !checking && (
            <Button onClick={() => void servers.refetch()}>{t("Retry")}</Button>
          )}
          {ready && hasServers && !tunneled && (
            <Button
              className="h-auto min-h-9 whitespace-normal"
              variant="outline"
              onClick={() => handleDelete("detach")}
              disabled={isDeleting}
            >
              {isDeleting && deleteIntegration.variables?.serverStrategy === "detach"
                ? t("Deleting...")
                : t("Delete integration, keep servers")}
            </Button>
          )}
          {ready && !tunneled && (
            <Button
              className="h-auto min-h-9 whitespace-normal"
              variant="destructive"
              onClick={() => handleDelete(hasServers ? "delete" : "none")}
              disabled={isDeleting}
            >
              {isDeleting && deleteIntegration.variables?.serverStrategy !== "detach"
                ? t("Deleting...")
                : hasServers
                  ? t("Delete integration and servers")
                  : t("Delete")}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
