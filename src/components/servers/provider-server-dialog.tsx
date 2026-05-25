import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import {
  useServerRegions,
  useServerSizes,
  useAddProviderServer,
} from "@/hooks/queries/use-servers";
import { getProviderDisplayName } from "@/lib/integrations";
import {
  useIntegrations,
  useIsVpsIntegration,
  useProviders,
} from "@/hooks/queries/use-integrations";
import type { IntegrationType } from "@/types";
import { getErrorMessage } from "@/lib/utils";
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
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SelectWrapItem } from "@/components/composed/select-wrap-item";
import { Spinner } from "@/components/ui/spinner";
import { FormError } from "@/components/ui/form-error";
import {
  CloudflareTunnelField,
  useCloudflareTunnelField,
} from "@/components/servers/cloudflare-tunnel-field";

interface ProviderServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function ProviderServerDialog({ open, onOpenChange }: ProviderServerDialogProps) {
  const { t } = useTranslation();

  const [selectedIntegrationId, setSelectedIntegrationId] = useState("");
  const [selectedRegion, setSelectedRegion] = useState("");
  const [selectedSize, setSelectedSize] = useState("");
  const [name, setName] = useState("");

  const tunnelField = useCloudflareTunnelField(open);

  const { data: allIntegrations = [] } = useIntegrations(open);
  const { data: providers = [] } = useProviders();
  const isVpsIntegration = useIsVpsIntegration();
  const vpsIntegrations = allIntegrations.filter(isVpsIntegration);

  // Base UI's <Select.Value> only knows an option's label once its item has
  // mounted (the popup was opened). Since the provider can be auto-selected
  // below without ever opening the popup, pass `items` so the trigger always
  // resolves the label instead of falling back to the raw id.
  const providerOptions = vpsIntegrations.map((i) => ({
    value: i.id,
    label: getProviderDisplayName(providers, i.provider as IntegrationType),
  }));

  const { data: regions = [], isLoading: isLoadingRegions } =
    useServerRegions(selectedIntegrationId);
  const { data: sizes = [], isLoading: isLoadingSizes } = useServerSizes(selectedIntegrationId);

  const addServer = useAddProviderServer();
  const error = addServer.error
    ? getErrorMessage(addServer.error, t("Error creating server"))
    : null;

  // Auto-select when only one VPS integration
  useEffect(() => {
    if (open && vpsIntegrations.length === 1 && !selectedIntegrationId) {
      setSelectedIntegrationId(vpsIntegrations[0].id);
    }
  }, [open, vpsIntegrations, selectedIntegrationId]);

  // Reset selections when integration changes
  useEffect(() => {
    setSelectedRegion("");
    setSelectedSize("");
  }, [selectedIntegrationId]);

  // Filter sizes by selected region
  const filteredSizes = selectedRegion
    ? sizes.filter(
        (s) => s.availableRegions.length === 0 || s.availableRegions.includes(selectedRegion),
      )
    : sizes;

  // Map to value/label so the trigger shows the label (same Base UI reason as
  // the provider select).
  const regionOptions = regions.map((r) => ({ value: r.slug, label: r.displayName }));
  const sizeOptions = filteredSizes.map((s) => ({
    value: s.slug,
    label: `${s.displayName} — ${s.specs.vcpus} vCPU, ${Math.round(
      s.specs.memoryMb / 1024,
    )}GB RAM, ${s.specs.diskGb}GB — $${s.priceMonthly.toFixed(2)}/mo`,
  }));

  useDialogReset(open, () => {
    setSelectedIntegrationId("");
    setSelectedRegion("");
    setSelectedSize("");
    setName("");
    tunnelField.reset();
    addServer.reset();
  });

  function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim() || !selectedIntegrationId || !selectedRegion || !selectedSize) return;
    if (tunnelField.incomplete) return;

    addServer.mutate(
      {
        name: name.trim(),
        integrationId: selectedIntegrationId,
        regionSlug: selectedRegion,
        sizeSlug: selectedSize,
        tunnel: tunnelField.tunnel,
      },
      {
        onSuccess: () => onOpenChange(false),
      },
    );
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false} className="flex flex-col">
        <form onSubmit={handleSubmit} className="flex min-w-0 flex-col gap-4">
          <DialogHeader>
            <DialogTitle>{t("Create cloud server")}</DialogTitle>
            <DialogDescription>
              {t("Provision a new server on a cloud provider.")}
            </DialogDescription>
          </DialogHeader>
          <div className="flex min-w-0 flex-col gap-3">
            {/* Name */}
            <div className="flex flex-col gap-1.5">
              <Label htmlFor="provider-server-name">{t("Server name")}</Label>
              <Input
                id="provider-server-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="my-server"
                required
              />
            </div>

            {/* Integration */}
            <div className="flex flex-col gap-1.5">
              <Label>{t("Provider")}</Label>
              <Select
                value={selectedIntegrationId}
                onValueChange={(v) => v && setSelectedIntegrationId(v)}
                items={providerOptions}
              >
                <SelectTrigger className="w-full">
                  <SelectValue
                    className="!block min-w-0 truncate"
                    placeholder={t("Select a provider")}
                  />
                </SelectTrigger>
                <SelectContent>
                  {providerOptions.map((opt) => (
                    <SelectWrapItem key={opt.value} value={opt.value}>
                      {opt.label}
                    </SelectWrapItem>
                  ))}
                </SelectContent>
              </Select>
            </div>

            {/* Region */}
            <div className="flex flex-col gap-1.5">
              <Label>{t("Region")}</Label>
              {isLoadingRegions ? (
                <div className="flex items-center gap-2 text-sm text-muted-foreground">
                  <Spinner className="size-4" />
                  {t("Loading regions...")}
                </div>
              ) : (
                <Select
                  value={selectedRegion}
                  onValueChange={(v) => v && setSelectedRegion(v)}
                  disabled={regions.length === 0}
                  items={regionOptions}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue
                      className="!block min-w-0 truncate"
                      placeholder={t("Select a region")}
                    />
                  </SelectTrigger>
                  <SelectContent>
                    {regionOptions.map((opt) => (
                      <SelectWrapItem key={opt.value} value={opt.value}>
                        {opt.label}
                      </SelectWrapItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
            </div>

            {/* Size */}
            <div className="flex flex-col gap-1.5">
              <Label>{t("Size")}</Label>
              {isLoadingSizes ? (
                <div className="flex items-center gap-2 text-sm text-muted-foreground">
                  <Spinner className="size-4" />
                  {t("Loading sizes...")}
                </div>
              ) : (
                <Select
                  value={selectedSize}
                  onValueChange={(v) => v && setSelectedSize(v)}
                  disabled={filteredSizes.length === 0}
                  items={sizeOptions}
                >
                  <SelectTrigger className="w-full">
                    <SelectValue
                      className="!block min-w-0 truncate"
                      placeholder={t("Select a size")}
                    />
                  </SelectTrigger>
                  <SelectContent>
                    {sizeOptions.map((opt) => (
                      <SelectWrapItem key={opt.value} value={opt.value}>
                        {opt.label}
                      </SelectWrapItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
            </div>

            <CloudflareTunnelField field={tunnelField} />
          </div>

          <FormError message={error} />

          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              onClick={() => onOpenChange(false)}
              disabled={addServer.isPending}
            >
              {t("Cancel")}
            </Button>
            <Button
              type="submit"
              disabled={
                addServer.isPending ||
                !name.trim() ||
                !selectedIntegrationId ||
                !selectedRegion ||
                !selectedSize ||
                tunnelField.incomplete
              }
            >
              {addServer.isPending ? t("Creating...") : t("Create server")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
