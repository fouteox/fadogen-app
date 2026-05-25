import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { events } from "@/bindings";
import {
  useCancelProvisioning,
  useProvisionServer,
  useReprovisionServer,
} from "@/hooks/queries/use-servers";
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
  /**
   * "provision" (first run, connects with the initial credentials) or
   * "reprovision" (already-provisioned server, reconnects as the admin identity
   * and re-runs the playbooks). Selected by the caller from the server state.
   */
  mode?: "provision" | "reprovision";
}

export function ProvisionServerDialog({
  server,
  open,
  onOpenChange,
  mode = "provision",
}: ProvisionServerDialogProps) {
  const { t } = useTranslation();
  const provision = useProvisionServer();
  const reprovision = useReprovisionServer();
  const cancel = useCancelProvisioning();

  const isReprovision = mode === "reprovision";
  const action = isReprovision ? reprovision : provision;

  const [progress, setProgress] = useState("");
  const [logs, setLogs] = useState<string[]>([]);

  const running = action.isPending;
  const error = action.error
    ? getErrorMessage(
        action.error,
        isReprovision ? t("Re-provisioning failed") : t("Provisioning failed"),
      )
    : null;

  useDialogReset(open, () => {
    setProgress("");
    setLogs([]);
    action.reset();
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

  function handleRun() {
    setProgress("");
    setLogs([]);
    action.reset();
    action.mutate(server.id);
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="flex max-h-[calc(100%-2rem)] flex-col gap-0 sm:max-w-2xl"
      >
        <DialogHeader>
          <DialogTitle>
            {isReprovision
              ? t("Re-provision {{name}}", { name: server.name })
              : t("Provision {{name}}", { name: server.name })}
          </DialogTitle>
          <DialogDescription>
            {isReprovision
              ? t("Reconnect as admin and re-run the provisioning playbooks ({{ip}}).", {
                  ip: server.ip,
                })
              : t("Install Docker and harden the server over SSH ({{ip}}).", { ip: server.ip })}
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
          {action.isSuccess && (
            <p className="text-success text-sm">
              {isReprovision
                ? t("Server re-provisioned successfully.")
                : t("Server provisioned successfully.")}
            </p>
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
              <Button type="button" onClick={handleRun}>
                {isReprovision
                  ? action.isSuccess
                    ? t("Re-provision again")
                    : t("Re-provision")
                  : action.isSuccess
                    ? t("Provision again")
                    : t("Provision")}
              </Button>
            </>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
