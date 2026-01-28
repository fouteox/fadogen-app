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
import type { ServiceVersionInfo, PortValidation } from "@/types";

interface ServiceConfigDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  service: ServiceVersionInfo;
  onSave: (port: number, autoStart: boolean) => Promise<void>;
  isOperating: boolean;
}

export function ServiceConfigDialog({
  open,
  onOpenChange,
  service,
  onSave,
  isOperating,
}: ServiceConfigDialogProps) {
  const { t } = useTranslation();
  const getServiceDisplayNameById = useDatastoreStore((state) => state.getServiceDisplayNameById);
  const [port, setPort] = useState(service.port);
  const [autoStart, setAutoStart] = useState(service.autoStart);
  const [portValidation, setPortValidation] = useState<PortValidation | null>(null);
  const [isValidatingPort, setIsValidatingPort] = useState(false);

  useEffect(() => {
    if (open) {
      setPort(service.port);
      setAutoStart(service.autoStart);
      setPortValidation(null);
    }
  }, [open, service.port, service.autoStart]);

  useEffect(() => {
    if (!port || port === service.port) {
      setPortValidation(null);
      return;
    }
    setIsValidatingPort(true);
    const timer = setTimeout(async () => {
      try {
        const validation = await validateServicePort(port, service.id);
        setPortValidation(validation);
      } finally {
        setIsValidatingPort(false);
      }
    }, 300);
    return () => clearTimeout(timer);
  }, [port, service.id, service.port]);

  const isPortValid = !portValidation || portValidation.status !== "in_use_by_service";
  const hasChanges = port !== service.port || autoStart !== service.autoStart;

  const handleSave = async () => {
    await onSave(port, autoStart);
    onOpenChange(false);
  };

  const handleClose = () => {
    if (!isOperating) {
      onOpenChange(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>{t("Configuration")}</DialogTitle>
          <DialogDescription>
            {service.displayName} {service.major}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <div className="space-y-2">
            <label className="text-sm font-medium">{t("Port")}</label>
            <Input
              type="number"
              value={port || ""}
              onChange={(e) => setPort(parseInt(e.target.value) || 0)}
              min={1}
              max={65535}
              disabled={isOperating}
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
          </div>

          <div className="flex items-center gap-2">
            <Checkbox
              id="auto-start-config"
              checked={autoStart}
              onCheckedChange={(checked) => setAutoStart(checked === true)}
              disabled={isOperating}
            />
            <Label htmlFor="auto-start-config" className="text-sm font-normal">{t("Start automatically")}</Label>
          </div>
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={handleClose} disabled={isOperating}>
            {t("Cancel")}
          </Button>
          <Button
            onClick={handleSave}
            disabled={isOperating || !hasChanges || !isPortValid || isValidatingPort}
          >
            {t("Save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
