import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { events } from "@/bindings";
import { useCancelProvisioning, useProvisionServer } from "@/hooks/queries/use-servers";
import { useDialogReset } from "@/hooks/use-dialog-reset";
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
import { LogsViewer } from "@/components/logs-viewer";

const MAX_LOG_LINES = 1000;

interface ProvisionServerDialogProps {
  server: Server;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function ProvisionServerDialog({ server, open, onOpenChange }: ProvisionServerDialogProps) {
  const { t } = useTranslation();
  const provision = useProvisionServer();
  const cancel = useCancelProvisioning();

  const [progress, setProgress] = useState("");
  const [logs, setLogs] = useState<string[]>([]);

  const running = provision.isPending;
  const error = provision.error ? getErrorMessage(provision.error, t("Provisioning failed")) : null;

  useDialogReset(open, () => {
    setProgress("");
    setLogs([]);
    provision.reset();
    cancel.reset();
  });

  // Stream progress + logs for this server while the dialog is open.
  useEffect(() => {
    if (!open) return;

    const unlistenProgress = events.provisioningProgress.listen((event) => {
      if (event.payload.serverId === server.id) {
        setProgress(event.payload.progress);
      }
    });
    const unlistenLog = events.provisioningLog.listen((event) => {
      if (event.payload.serverId === server.id) {
        setLogs((prev) => [...prev, event.payload.line].slice(-MAX_LOG_LINES));
      }
    });

    return () => {
      void unlistenProgress.then((fn) => fn());
      void unlistenLog.then((fn) => fn());
    };
  }, [open, server.id]);

  function handleProvision() {
    setProgress("");
    setLogs([]);
    provision.reset();
    provision.mutate(server.id);
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="flex max-h-[calc(100%-2rem)] flex-col gap-0 sm:max-w-2xl"
      >
        <DialogHeader>
          <DialogTitle>{t("Provision {{name}}", { name: server.name })}</DialogTitle>
          <DialogDescription>
            {t("Install Docker and harden the server over SSH ({{ip}}).", { ip: server.ip })}
          </DialogDescription>
        </DialogHeader>

        <div className="mt-4 flex min-h-0 flex-1 flex-col gap-4">
          {(running || progress) && (
            <p className="text-muted-foreground truncate text-sm" aria-live="polite">
              {progress || t("Starting...")}
            </p>
          )}

          {(logs.length > 0 || running) && (
            <LogsViewer logs={logs} title={t("Provisioning logs")} />
          )}

          <FormError message={error} />
          {provision.isSuccess && (
            <p className="text-success text-sm">{t("Server provisioned successfully.")}</p>
          )}
        </div>

        <DialogFooter className="mt-4">
          {running ? (
            <Button
              variant="outline"
              type="button"
              onClick={() => cancel.mutate(server.id)}
              disabled={cancel.isPending}
            >
              {t("Cancel provisioning")}
            </Button>
          ) : (
            <>
              <Button variant="outline" type="button" onClick={() => onOpenChange(false)}>
                {t("Close")}
              </Button>
              <Button type="button" onClick={handleProvision}>
                {provision.isSuccess ? t("Provision again") : t("Provision")}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
