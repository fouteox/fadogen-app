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
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select";
import { Spinner } from "@/components/ui/spinner";
import { FormError } from "@/components/ui/form-error";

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

  const { data: allIntegrations = [] } = useIntegrations(open);
  const { data: providers = [] } = useProviders();
  const isVpsIntegration = useIsVpsIntegration();
  const vpsIntegrations = allIntegrations.filter(isVpsIntegration);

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

  useDialogReset(open, () => {
    setSelectedIntegrationId("");
    setSelectedRegion("");
    setSelectedSize("");
    setName("");
    addServer.reset();
  });

  function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    if (!name.trim() || !selectedIntegrationId || !selectedRegion || !selectedSize) return;

    addServer.mutate(
      {
        name: name.trim(),
        integrationId: selectedIntegrationId,
        regionSlug: selectedRegion,
        sizeSlug: selectedSize,
      },
      {
        onSuccess: () => onOpenChange(false),
      },
    );
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false}>
        <form onSubmit={handleSubmit}>
          <DialogHeader>
            <DialogTitle>{t("Create cloud server")}</DialogTitle>
            <DialogDescription>
              {t("Provision a new server on a cloud provider.")}
            </DialogDescription>
          </DialogHeader>
          <div className="mt-4 flex flex-col gap-3">
            {/* Integration */}
            <div className="flex flex-col gap-1.5">
              <Label>{t("Provider")}</Label>
              <Select
                value={selectedIntegrationId}
                onValueChange={(v) => v && setSelectedIntegrationId(v)}
              >
                <SelectTrigger>
                  <SelectValue placeholder={t("Select a provider")} />
                </SelectTrigger>
                <SelectContent>
                  {vpsIntegrations.map((i) => (
                    <SelectItem key={i.id} value={i.id}>
                      {getProviderDisplayName(providers, i.provider as IntegrationType)}
                    </SelectItem>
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
                >
                  <SelectTrigger>
                    <SelectValue placeholder={t("Select a region")} />
                  </SelectTrigger>
                  <SelectContent>
                    {regions.map((r) => (
                      <SelectItem key={r.slug} value={r.slug}>
                        {r.displayName}
                      </SelectItem>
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
                >
                  <SelectTrigger>
                    <SelectValue placeholder={t("Select a size")} />
                  </SelectTrigger>
                  <SelectContent>
                    {filteredSizes.map((s) => (
                      <SelectItem key={s.slug} value={s.slug}>
                        {s.displayName} — {s.specs.vcpus} vCPU,{" "}
                        {Math.round(s.specs.memoryMb / 1024)}GB RAM, {s.specs.diskGb}GB — $
                        {s.priceMonthly?.toFixed(2) ?? "?"}/mo
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              )}
            </div>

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
          </div>

          <FormError message={error} className="mt-2" />

          <DialogFooter className="mt-4">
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
                !selectedSize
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
