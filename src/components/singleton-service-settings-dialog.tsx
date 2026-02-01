import { useState, useEffect } from "react";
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
import { validateServicePort } from "@/lib/api";
import { useDatastoreStore } from "@/stores/datastore";
import type { PortValidation } from "@/types";

interface SingletonServiceSettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  mode: "install" | "config";
  serviceName: string;
  portLabel: string;
  defaultPort: number;
  defaultAutoStart?: boolean;
  onSubmit: (port: number, autoStart: boolean) => Promise<void>;
  isSubmitting: boolean;
  portHint?: string;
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
}: SingletonServiceSettingsDialogProps) {
  const { t } = useTranslation();
  const getServiceDisplayNameById = useDatastoreStore((state) => state.getServiceDisplayNameById);
  const [port, setPort] = useState(defaultPort);
  const [autoStart, setAutoStart] = useState(defaultAutoStart);
  const [portValidation, setPortValidation] = useState<PortValidation | null>(null);
  const [isValidatingPort, setIsValidatingPort] = useState(false);

  useEffect(() => {
    if (open) {
      setPort(defaultPort);
      setAutoStart(defaultAutoStart);
      setPortValidation(null);
    }
  }, [open, defaultPort, defaultAutoStart]);

  useEffect(() => {
    if (!port || (mode === "config" && port === defaultPort)) {
      setPortValidation(null);
      return;
    }
    setIsValidatingPort(true);
    const timer = setTimeout(async () => {
      try {
        const validation = await validateServicePort(port);
        setPortValidation(validation);
      } finally {
        setIsValidatingPort(false);
      }
    }, 300);
    return () => clearTimeout(timer);
  }, [port, defaultPort, mode]);

  const isPortValid = !portValidation || portValidation.status !== "in_use_by_service";
  const hasChanges = mode === "install" || port !== defaultPort || autoStart !== defaultAutoStart;

  const title = mode === "install"
    ? t("Install {{name}}", { name: serviceName })
    : t("{{name}} Settings", { name: serviceName });

  const submitLabel = mode === "install" ? t("Install") : t("Save");

  const handleSubmit = async () => {
    await onSubmit(port, autoStart);
  };

  const handleClose = () => {
    if (!isSubmitting) {
      onOpenChange(false);
    }
  };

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
            <label className="text-sm font-medium">{portLabel}</label>
            <Input
              type="number"
              value={port || ""}
              onChange={(e) => setPort(parseInt(e.target.value) || 0)}
              min={1}
              max={65535}
              disabled={isSubmitting}
            />
            {portValidation && portValidation.status === "in_use_by_service" && (
              <p className="text-sm text-destructive">
                {t("Port is in use by {{service}}.", {
                  service: getServiceDisplayNameById(portValidation.serviceId),
                })}
              </p>
            )}
            {portValidation && portValidation.status === "in_use_by_system" && (
              <p className="text-sm text-warning">
                {t("Port is in use by {{name}} (PID {{pid}}). The service may fail to start.", {
                  name: portValidation.processName,
                  pid: portValidation.pid,
                })}
              </p>
            )}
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
