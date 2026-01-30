import { useState, useEffect, useMemo } from "react";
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
import {
  Select,
  SelectContent,
  SelectGroup,
  SelectItem,
  SelectLabel,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { suggestServicePort, validateServicePort } from "@/lib/api";
import { useDatastoreStore } from "@/stores/datastore";
import { SERVICE_CATEGORY, type AvailableServiceVersion, type ServiceCategory, type PortValidation } from "@/types";

interface AddServiceDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  category: ServiceCategory;
  availableServices: AvailableServiceVersion[];
  onInstall: (service: AvailableServiceVersion, port: number, autoStart: boolean) => void;
  isInstalling: boolean;
}

export function AddServiceDialog({
  open,
  onOpenChange,
  category,
  availableServices,
  onInstall,
  isInstalling,
}: AddServiceDialogProps) {
  const { t } = useTranslation();
  const [selectedService, setSelectedService] = useState<string>("");
  const [port, setPort] = useState<number>(0);
  const [autoStart, setAutoStart] = useState(true);
  const [portValidation, setPortValidation] = useState<PortValidation | null>(null);
  const [isValidatingPort, setIsValidatingPort] = useState(false);

  const installedServices = useDatastoreStore((state) => state.services);
  const getServiceDisplayNameById = useDatastoreStore((state) => state.getServiceDisplayNameById);

  const groupedItems = useMemo(() => {
    const filtered = availableServices.filter((s) => {
      const isInstalled = installedServices.some(
        (svc) => svc.serviceType === s.serviceType && svc.major === s.major
      );
      return s.category === category && !isInstalled;
    });

    const groups = new Map<string, { displayName: string; items: { value: string; label: string }[] }>();
    for (const s of filtered) {
      const existing = groups.get(s.serviceType);
      const item = {
        value: `${s.serviceType}:${s.major}`,
        label: `${s.displayName} ${s.major}`,
      };

      if (existing) {
        existing.items.push(item);
      } else {
        groups.set(s.serviceType, {
          displayName: s.displayName,
          items: [item],
        });
      }
    }

    // Sort items by major version descending
    for (const group of groups.values()) {
      group.items.sort((a, b) => {
        const majorA = parseInt(a.value.split(":")[1]);
        const majorB = parseInt(b.value.split(":")[1]);
        return majorB - majorA;
      });
    }

    return groups;
  }, [category, availableServices, installedServices]);

  const selectedLabel = useMemo(() => {
    if (!selectedService) return null;
    for (const group of groupedItems.values()) {
      const item = group.items.find((i) => i.value === selectedService);
      if (item) return item.label;
    }
    return null;
  }, [selectedService, groupedItems]);

  useEffect(() => {
    if (open && groupedItems.size > 0 && !selectedService) {
      const firstGroup = groupedItems.values().next().value;
      if (firstGroup?.items[0]) {
        setSelectedService(firstGroup.items[0].value);
      }
    }
  }, [open, groupedItems, selectedService]);

  useEffect(() => {
    if (!selectedService) return;
    const [serviceType] = selectedService.split(":");
    suggestServicePort(serviceType).then(setPort);
  }, [selectedService]);

  useEffect(() => {
    if (!port) return;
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
  }, [port]);

  const handleClose = () => {
    if (!isInstalling) {
      setSelectedService("");
      setPort(0);
      setAutoStart(true);
      setPortValidation(null);
      onOpenChange(false);
    }
  };

  const handleInstall = () => {
    if (!selectedService || !port) return;
    const [serviceType, major] = selectedService.split(":");
    const service = availableServices.find(
      (s) => s.serviceType === serviceType && s.major === major
    );
    if (service) {
      onInstall(service, port, autoStart);
    }
  };

  const isPortValid = portValidation?.status !== "in_use_by_service";
  const canInstall = selectedService && port > 0 && isPortValid && !isValidatingPort;

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>
            {t(category === SERVICE_CATEGORY.DATABASE ? "Add Database" : "Add Cache")}
          </DialogTitle>
          <DialogDescription>
            {t("Select a service to install and configure its settings.")}
          </DialogDescription>
        </DialogHeader>

        {groupedItems.size > 0 ? (
          <>
            <div className="space-y-4">
              <div className="space-y-2">
                <label className="text-sm font-medium">{t("Service")}</label>
                <Select value={selectedService} onValueChange={(value) => value && setSelectedService(value)}>
                  <SelectTrigger className="w-full">
                    <SelectValue placeholder={t("Select a service")}>
                      {selectedLabel}
                    </SelectValue>
                  </SelectTrigger>
                  <SelectContent>
                    {Array.from(groupedItems.entries()).map(([serviceType, group]) => (
                      <SelectGroup key={serviceType}>
                        <SelectLabel>{group.displayName}</SelectLabel>
                        {group.items.map((item) => (
                          <SelectItem key={item.value} value={item.value}>
                            {item.label}
                          </SelectItem>
                        ))}
                      </SelectGroup>
                    ))}
                  </SelectContent>
                </Select>
              </div>

              <div className="space-y-2">
                <label className="text-sm font-medium">{t("Port")}</label>
                <Input
                  type="number"
                  value={port || ""}
                  onChange={(e) => setPort(parseInt(e.target.value) || 0)}
                  placeholder="3306"
                  min={1}
                  max={65535}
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
                  id="auto-start"
                  checked={autoStart}
                  onCheckedChange={(checked) => setAutoStart(checked === true)}
                />
                <Label htmlFor="auto-start" className="text-sm font-normal">{t("Start automatically")}</Label>
              </div>
            </div>

            <DialogFooter>
              <Button variant="outline" onClick={handleClose} disabled={isInstalling}>
                {t("Cancel")}
              </Button>
              <Button onClick={handleInstall} disabled={!canInstall || isInstalling}>
                {isInstalling ? t("Installing...") : t("Install")}
              </Button>
            </DialogFooter>
          </>
        ) : (
          <>
            <p className="text-sm text-muted-foreground">
              {t("All available services are already installed.")}
            </p>
            <DialogFooter>
              <Button variant="outline" onClick={handleClose}>
                {t("Close")}
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
