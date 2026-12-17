import { OptionsError } from "./options-error";
import { useGuardedDialogClose } from "@/hooks/use-guarded-dialog-close";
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

  const sizeSlug = useStore(form.store, (s) => s.values.sizeSlug);
  const regionQuery = useServerRegions(integrationId);
  const { data: regions = [], isLoading: isLoadingRegions } = regionQuery;
  const sizeQuery = useServerSizes(integrationId);
  const { data: sizes = [], isLoading: isLoadingSizes } = sizeQuery;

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

  const available =
    vpsIntegrations.some((item) => item.id === integrationId) &&
    regionQuery.isSuccess &&
    !regionQuery.isFetching &&
    regions.some((item) => item.slug === regionSlug) &&
    sizeQuery.isSuccess &&
    !sizeQuery.isFetching &&
    filteredSizes.some((item) => item.slug === sizeSlug);

  // The provider catalogue can change while the dialog is open.
  useEffect(() => {
    if (!open) return;
    if (integrationId && !vpsIntegrations.some((item) => item.id === integrationId)) {
      form.setFieldValue("integrationId", "");
      form.setFieldValue("regionSlug", "");
      form.setFieldValue("sizeSlug", "");
    } else if (
      regionSlug &&
      regionQuery.isSuccess &&
      !regions.some((item) => item.slug === regionSlug)
    ) {
      form.setFieldValue("regionSlug", "");
      form.setFieldValue("sizeSlug", "");
    } else if (
      sizeSlug &&
      sizeQuery.isSuccess &&
      !filteredSizes.some((item) => item.slug === sizeSlug)
    ) {
      form.setFieldValue("sizeSlug", "");
    }
  }, [
    open,
    integrationId,
    vpsIntegrations,
    regionSlug,
    regionQuery.isSuccess,
    regions,
    sizeSlug,
    sizeQuery.isSuccess,
    filteredSizes,
    form,
  ]);

  const regionOptions = regions.map((r) => ({ value: r.slug, label: r.displayName }));
  const sizeOptions = filteredSizes.map((s) => ({
    value: s.slug,
    label: `${s.displayName}, ${s.specs.vcpus} vCPU, ${Math.round(
      s.specs.memoryMb / 1024,
    )}GB RAM, ${s.specs.diskGb}GB, $${s.priceMonthly.toFixed(2)}/mo`,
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

  const close = useGuardedDialogClose(addServer.isPending, onOpenChange);
  return (
    <Dialog open={open} onOpenChange={close}>
      <DialogContent showCloseButton={false} className="flex flex-col">
        <form
          onSubmit={(e) => {
            e.preventDefault();
            if (available && !addServer.isPending) form.handleSubmit();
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
                  <Label htmlFor="server-provider">{t("Provider")}</Label>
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
                    <SelectTrigger id="server-provider" className="w-full">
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
                  <Label htmlFor="server-region">{t("Region")}</Label>
                  {isLoadingRegions ? (
                    <div
                      role="status"
                      className="flex items-center gap-2 text-sm text-muted-foreground"
                    >
                      <Spinner className="size-4" />
                      {t("Loading regions...")}
                    </div>
                  ) : regionQuery.isError ? (
                    <OptionsError label={t("Region")} retry={regionQuery.refetch} />
                  ) : integrationId && regions.length === 0 ? (
                    <p role="status" className="text-xs text-muted-foreground">
                      {t("No regions available.")}
                    </p>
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
                      <SelectTrigger id="server-region" className="w-full">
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
                  <Label htmlFor="server-size">{t("Size")}</Label>
                  {isLoadingSizes ? (
                    <div
                      role="status"
                      className="flex items-center gap-2 text-sm text-muted-foreground"
                    >
                      <Spinner className="size-4" />
                      {t("Loading sizes...")}
                    </div>
                  ) : sizeQuery.isError ? (
                    <OptionsError label={t("Size")} retry={sizeQuery.refetch} />
                  ) : integrationId && filteredSizes.length === 0 ? (
                    <p role="status" className="text-xs text-muted-foreground">
                      {t("No sizes available for this selection.")}
                    </p>
                  ) : (
                    <Select
                      value={field.state.value}
                      onValueChange={(v) => v && field.handleChange(v)}
                      disabled={filteredSizes.length === 0}
                      items={sizeOptions}
                    >
                      <SelectTrigger id="server-size" className="w-full">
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
            <Button variant="outline" type="button" onClick={close} disabled={addServer.isPending}>
              {t("Cancel")}
            </Button>
            <form.Subscribe
              selector={(s) => ({ canSubmit: s.canSubmit, isSubmitting: s.isSubmitting })}
              children={({ canSubmit, isSubmitting }) => (
                <Button type="submit" disabled={!canSubmit || isSubmitting || !available}>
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
