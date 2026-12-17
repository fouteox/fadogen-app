import { parsePort } from "@/lib/port-input";
import { useEffect, useMemo, useRef } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { useStore } from "@tanstack/react-form";
import { z } from "zod/v4";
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
import { useAppForm } from "@/hooks/form";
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

const addServiceSchema = z.object({
  service: z.string().min(1),
  port: z.string().refine((s) => parsePort(s) !== null),
  autoStart: z.boolean(),
});

export function AddServiceDialog({
  open,
  onOpenChange,
  category,
  availableServices,
  onInstall,
  isInstalling,
}: AddServiceDialogProps) {
  const { t } = useTranslation();
  const installedServices = useAllServices();

  const form = useAppForm({
    defaultValues: { service: "", port: "", autoStart: true },
    validators: { onChange: addServiceSchema },
    onSubmit: ({ value }) => {
      const [type, major] = value.service.split(":");
      const service = availableServices.find((s) => s.serviceType === type && s.major === major);
      const port = parsePort(value.port);
      if (service && port !== null) {
        onInstall(service, port, value.autoStart);
      }
    },
  });

  const selectedService = useStore(form.store, (s) => s.values.service);
  const portNum = parsePort(useStore(form.store, (s) => s.values.port));

  const selectedAvailableService = selectedService
    ? availableServices.find((s) => `${s.serviceType}:${s.major}` === selectedService)
    : undefined;
  const { data: suggestedPort } = useQuery(
    datastoreQueries.suggestPort(selectedAvailableService?.serviceType),
  );

  // Pre-fill the port with the backend suggestion once per selected service.
  // Keyed on `selectedService` so a query refetch (same service) never overwrites
  // a port the user has since edited; only a new selection re-applies a default.
  const suggestedForService = useRef<string | null>(null);
  useEffect(() => {
    if (suggestedPort != null && suggestedForService.current !== selectedService) {
      suggestedForService.current = selectedService;
      form.setFieldValue("port", suggestedPort.toString());
    }
  }, [suggestedPort, selectedService, form]);

  const { portValidation, isValidatingPort, isPortValid, failed, retry } = usePortValidation(
    portNum,
    null,
    open,
  );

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

    // Sort items by major version descending.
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
        form.setFieldValue("service", firstGroup.items[0].value);
      }
    }
  }, [open, groupedItems, selectedService, form]);

  const handleClose = () => {
    if (!isInstalling) {
      suggestedForService.current = null;
      form.reset();
      onOpenChange(false);
    }
  };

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
          <form
            onSubmit={(e) => {
              e.preventDefault();
              if (selectedLabel && !isInstalling && isPortValid && !isValidatingPort)
                form.handleSubmit();
            }}
          >
            <div className="space-y-4">
              <form.AppField
                name="service"
                children={(field) => (
                  <div className="space-y-2">
                    <Label htmlFor="service-version">{t("Service")}</Label>
                    <Select
                      value={selectedLabel ? field.state.value : null}
                      onValueChange={(value) => value && field.handleChange(value)}
                    >
                      <SelectTrigger id="service-version" className="w-full">
                        <SelectValue placeholder={t("Select a service")}>
                          {selectedLabel}
                        </SelectValue>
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
                )}
              />

              <form.AppField
                name="port"
                children={(field) => (
                  <div className="space-y-2">
                    <Label htmlFor="service-port">{t("Port")}</Label>
                    <Input
                      type="number"
                      id="service-port"
                      aria-invalid={field.state.meta.isTouched && !isPortValid}
                      aria-describedby="service-port-error"
                      value={field.state.value}
                      onChange={(e) => field.handleChange(e.target.value)}
                      placeholder="3306"
                      min={1}
                      max={65535}
                    />
                    <div id="service-port-error">
                      <PortValidationMessage
                        validation={portValidation}
                        invalid={field.state.meta.isTouched && portNum === null}
                        failed={failed}
                        retry={retry}
                      />
                    </div>
                  </div>
                )}
              />

              <form.AppField
                name="autoStart"
                children={(field) => (
                  <div className="flex items-center gap-2">
                    <Checkbox
                      id="auto-start"
                      checked={field.state.value}
                      onCheckedChange={(checked) => field.handleChange(checked === true)}
                    />
                    <Label htmlFor="auto-start" className="text-sm font-normal">
                      {t("Start automatically")}
                    </Label>
                  </div>
                )}
              />
            </div>

            <DialogFooter className="mt-4">
              <Button variant="outline" type="button" onClick={handleClose} disabled={isInstalling}>
                {t("Cancel")}
              </Button>
              <form.Subscribe
                selector={(s) => ({ canSubmit: s.canSubmit, isSubmitting: s.isSubmitting })}
                children={({ canSubmit }) => (
                  <Button
                    type="submit"
                    disabled={
                      !selectedLabel ||
                      !canSubmit ||
                      isInstalling ||
                      !isPortValid ||
                      isValidatingPort
                    }
                  >
                    {isInstalling ? t("Installing...") : t("Install")}
                  </Button>
                )}
              />
            </DialogFooter>
          </form>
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
