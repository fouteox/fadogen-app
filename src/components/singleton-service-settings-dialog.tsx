import { parsePort } from "@/lib/port-input";
import { useState } from "react";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { PortValidationMessage } from "@/components/port-validation-message";
import { usePortValidation } from "@/hooks/use-port-validation";
import { useDialogReset } from "@/hooks/use-dialog-reset";

interface SingletonServiceSettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  mode: "install" | "config";
  serviceName: string;
  portLabel?: string;
  defaultPort: number;
  defaultAutoStart?: boolean;
  onSubmit: (port: number, autoStart: boolean) => void;
  isSubmitting: boolean;
  portHint?: string;
  serviceId?: string;
}

export function SingletonServiceSettingsDialog({
  open,
  onOpenChange,
  mode,
  serviceName,
  portLabel,
  defaultPort,
  defaultAutoStart = true,
  onSubmit,
  isSubmitting,
  portHint,
  serviceId,
}: SingletonServiceSettingsDialogProps) {
  const { t } = useTranslation();
  const [portInput, setPortInput] = useState(String(defaultPort));
  const port = parsePort(portInput);
  const [autoStart, setAutoStart] = useState(defaultAutoStart);
  const currentPort = mode === "config" ? defaultPort : null;
  const { portValidation, isValidatingPort, isPortValid, failed, retry } = usePortValidation(
    port,
    currentPort,
    open,
    serviceId,
  );

  useDialogReset(open, () => {
    setPortInput(String(defaultPort));
    setAutoStart(defaultAutoStart);
  });
  const hasChanges = mode === "install" || port !== defaultPort || autoStart !== defaultAutoStart;

  const title =
    mode === "install"
      ? t("Install {{name}}", { name: serviceName })
      : t("{{name}} Settings", { name: serviceName });

  const submitLabel = mode === "install" ? t("Install") : t("Save");

  const handleSubmit = () => {
    if (port !== null) onSubmit(port, autoStart);
  };

  const handleClose = useGuardedDialogClose(isSubmitting, onOpenChange);

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
          <DialogDescription>
            {t("Configure {{name}} settings.", { name: serviceName })}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="port-singleton">{portLabel ?? t("Port")}</Label>
            <Input
              id="port-singleton"
              type="number"
              value={portInput}
              aria-invalid={!isPortValid}
              aria-describedby="singleton-port-error"
              onChange={(e) => setPortInput(e.target.value)}
              min={1}
              max={65535}
              disabled={isSubmitting}
            />
            <div id="singleton-port-error">
              <PortValidationMessage
                validation={portValidation}
                invalid={port === null}
                failed={failed}
                retry={retry}
              />
            </div>
            {portHint && !portValidation && (
              <p className="text-xs text-muted-foreground">{portHint}</p>
            )}
          </div>

          <div className="flex items-center gap-2">
            <Checkbox
              id="auto-start-singleton"
              checked={autoStart}
              onCheckedChange={(checked) => setAutoStart(checked === true)}
              disabled={isSubmitting}
            />
            <Label htmlFor="auto-start-singleton" className="text-sm font-normal">
              {t("Start automatically")}
            </Label>
          </div>
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={handleClose} disabled={isSubmitting}>
            {t("Cancel")}
          </Button>
          <Button
            onClick={handleSubmit}
            disabled={isSubmitting || !hasChanges || !isPortValid || isValidatingPort}
          >
            {submitLabel}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
