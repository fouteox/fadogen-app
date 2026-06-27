import { useEffect, useState } from "react";
import { useNavigate } from "@tanstack/react-router";
import { useStore } from "@tanstack/react-form";
import { useTranslation } from "react-i18next";
import { error as logError } from "@tauri-apps/plugin-log";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { useAppForm, useErrorTranslator } from "@/hooks/form";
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
import { getErrorMessage } from "@/lib/utils";
import {
  providerServerFormOpts,
  providerServerSchema,
  tunnelFromValues,
} from "@/lib/schemas/server";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SelectWrapItem } from "@/components/composed/select-wrap-item";
import { Spinner } from "@/components/ui/spinner";
import { FormError } from "@/components/ui/form-error";
import { TunnelFieldGroup } from "@/components/servers/cloudflare-tunnel-field";

interface ProviderServerDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

export function ProviderServerDialog({ open, onOpenChange }: ProviderServerDialogProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const translateErrors = useErrorTranslator();
  const [serverError, setServerError] = useState<string | null>(null);

  const { data: allIntegrations = [] } = useIntegrations(open);
  const { data: providers = [] } = useProviders();
  const isVpsIntegration = useIsVpsIntegration();
  const vpsIntegrations = allIntegrations.filter(isVpsIntegration);

  const addServer = useAddProviderServer();

  const form = useAppForm({
    ...providerServerFormOpts,
    validators: { onChange: providerServerSchema },
    onSubmit: async ({ value }) => {
      setServerError(null);
      try {
        const server = await addServer.mutateAsync({
          name: value.name.trim(),
          integrationId: value.integrationId,
          regionSlug: value.regionSlug,
          sizeSlug: value.sizeSlug,
          tunnel: tunnelFromValues(value.tunnel),
        });
        onOpenChange(false);
        // The server's dedicated page polls for its IP, then auto-provisions.
        await navigate({ to: "/servers/$id", params: { id: server.id } });
      } catch (err: unknown) {
        void logError(`Failed to create server: ${err}`);
        setServerError(getErrorMessage(err, t("Error creating server")));
      }
    },
  });

  const integrationId = useStore(form.store, (s) => s.values.integrationId);
  const regionSlug = useStore(form.store, (s) => s.values.regionSlug);

  const { data: regions = [], isLoading: isLoadingRegions } = useServerRegions(integrationId);
  const { data: sizes = [], isLoading: isLoadingSizes } = useServerSizes(integrationId);

  // Base UI's <Select.Value> only knows an option's label once its item has
  // mounted (the popup was opened). Since the provider can be auto-selected
  // below without ever opening the popup, pass `items` so the trigger always
  // resolves the label instead of falling back to the raw id.
  const providerOptions = vpsIntegrations.map((i) => ({
    value: i.id,
    label: getProviderDisplayName(providers, i.provider),
  }));

  // Filter sizes by selected region.
  const filteredSizes = regionSlug
    ? sizes.filter(
        (s) => s.availableRegions.length === 0 || s.availableRegions.includes(regionSlug),
      )
    : sizes;

  const regionOptions = regions.map((r) => ({ value: r.slug, label: r.displayName }));
  const sizeOptions = filteredSizes.map((s) => ({
    value: s.slug,
    label: `${s.displayName} — ${s.specs.vcpus} vCPU, ${Math.round(
      s.specs.memoryMb / 1024,
    )}GB RAM, ${s.specs.diskGb}GB — $${s.priceMonthly.toFixed(2)}/mo`,
  }));

  // Auto-select when only one VPS integration.
  useEffect(() => {
    if (open && vpsIntegrations.length === 1 && !integrationId) {
      form.setFieldValue("integrationId", vpsIntegrations[0].id);
    }
  }, [open, vpsIntegrations, integrationId, form]);

  useDialogReset(open, () => {
    setServerError(null);
    form.reset();
    addServer.reset();
  });

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent showCloseButton={false} className="flex flex-col">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            form.handleSubmit();
          }}
          className="flex min-w-0 flex-col gap-4"
        >
          <DialogHeader>
            <DialogTitle>{t("Create cloud server")}</DialogTitle>
            <DialogDescription>
              {t("Provision a new server on a cloud provider.")}
            </DialogDescription>
          </DialogHeader>
          <div className="flex min-w-0 flex-col gap-3">
            {/* Name */}
            <form.AppField
              name="name"
              children={(field) => (
                <field.TextField
                  label={t("Server name")}
                  placeholder="my-server"
                  translateErrors={translateErrors}
                />
              )}
            />

            {/* Integration */}
            <form.AppField
              name="integrationId"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <Label>{t("Provider")}</Label>
                  <Select
                    value={field.state.value}
                    onValueChange={(v) => {
                      if (!v) return;
                      field.handleChange(v);
                      // Reset the dependent selections when the integration changes.
                      form.setFieldValue("regionSlug", "");
                      form.setFieldValue("sizeSlug", "");
                    }}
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
              )}
            />

            {/* Region */}
            <form.AppField
              name="regionSlug"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <Label>{t("Region")}</Label>
                  {isLoadingRegions ? (
                    <div className="flex items-center gap-2 text-sm text-muted-foreground">
                      <Spinner className="size-4" />
                      {t("Loading regions...")}
                    </div>
                  ) : (
                    <Select
                      value={field.state.value}
                      onValueChange={(v) => {
                        if (!v) return;
                        field.handleChange(v);
                        // A size valid in the previous region may be unavailable
                        // in the new one; clear it so a region-invalid size can't
                        // be submitted, then pre-select the first valid size.
                        const validSizes = sizes.filter(
                          (s) => s.availableRegions.length === 0 || s.availableRegions.includes(v),
                        );
                        form.setFieldValue("sizeSlug", validSizes[0]?.slug ?? "");
                      }}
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
              )}
            />

            {/* Size */}
            <form.AppField
              name="sizeSlug"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <Label>{t("Size")}</Label>
                  {isLoadingSizes ? (
                    <div className="flex items-center gap-2 text-sm text-muted-foreground">
                      <Spinner className="size-4" />
                      {t("Loading sizes...")}
                    </div>
                  ) : (
                    <Select
                      value={field.state.value}
                      onValueChange={(v) => v && field.handleChange(v)}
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
              )}
            />

            <TunnelFieldGroup form={form} fields="tunnel" active={open} />
          </div>

          <FormError message={serverError} />

          <DialogFooter>
            <Button
              variant="outline"
              type="button"
              onClick={() => onOpenChange(false)}
              disabled={addServer.isPending}
            >
              {t("Cancel")}
            </Button>
            <form.Subscribe
              selector={(s) => ({ canSubmit: s.canSubmit, isSubmitting: s.isSubmitting })}
              children={({ canSubmit, isSubmitting }) => (
                <Button type="submit" disabled={!canSubmit || isSubmitting}>
                  {isSubmitting ? t("Creating...") : t("Create server")}
                </Button>
              )}
            />
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
