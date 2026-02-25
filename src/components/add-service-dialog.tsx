import { useState, useEffect, useMemo } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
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
import { useAllServices } from "@/hooks/queries/use-datastore";
import { datastoreQueries } from "@/lib/queries/datastore";
import { usePortValidation } from "@/hooks/use-port-validation";
import { PortValidationMessage } from "@/components/port-validation-message";
import { SERVICE_CATEGORY, type AvailableServiceVersion, type ServiceCategory } from "@/types";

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

  const installedServices = useAllServices();

  const selectedAvailableService = selectedService
    ? availableServices.find((s) => `${s.serviceType}:${s.major}` === selectedService)
    : undefined;
  const { data: suggestedPort } = useQuery(
    datastoreQueries.suggestPort(selectedAvailableService?.serviceType),
  );

  useEffect(() => {
    if (suggestedPort != null) {
      setPort(suggestedPort);
    }
  }, [suggestedPort]);

  const { portValidation, isValidatingPort, isPortValid } = usePortValidation(port, null);

  const groupedItems = useMemo(() => {
    const filtered = availableServices.filter((s) => {
      const isInstalled = installedServices.some(
        (svc) => svc.serviceType === s.serviceType && svc.major === s.major,
      );
      return s.category === category && !isInstalled;
    });

    const groups = new Map<
      string,
      { displayName: string; items: { value: string; label: string }[] }
    >();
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

  const handleClose = () => {
    if (!isInstalling) {
      setSelectedService("");
      setPort(0);
      setAutoStart(true);
      onOpenChange(false);
    }
  };

  const handleInstall = () => {
    if (!selectedService || !port) return;
    const [type, major] = selectedService.split(":");
    const service = availableServices.find((s) => s.serviceType === type && s.major === major);
    if (service) {
      onInstall(service, port, autoStart);
    }
  };

  const canInstall = selectedService && port > 0 && isPortValid && !isValidatingPort;

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent showCloseButton={false}>
        <DialogHeader>
          <DialogTitle>
            {category === SERVICE_CATEGORY.DATABASE ? t("Add Database") : t("Add Cache")}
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
                <Select
                  value={selectedService}
                  onValueChange={(value) => value && setSelectedService(value)}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue placeholder={t("Select a service")}>{selectedLabel}</SelectValue>
                  </SelectTrigger>
                  <SelectContent>
                    {Array.from(groupedItems.entries()).map(([svcType, group]) => (
                      <SelectGroup key={svcType}>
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
                <PortValidationMessage validation={portValidation} />
              </div>

              <div className="flex items-center gap-2">
                <Checkbox
                  id="auto-start"
                  checked={autoStart}
                  onCheckedChange={(checked) => setAutoStart(checked === true)}
                />
                <Label htmlFor="auto-start" className="text-sm font-normal">
                  {t("Start automatically")}
                </Label>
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
