import { OptionsError } from "./options-error";
import { useEffect } from "react";
import { useStore } from "@tanstack/react-form";
import { useTranslation } from "react-i18next";
import { withFieldGroup } from "@/hooks/form";
import { tunnelDefaultValues } from "@/lib/schemas/server";
import { useCloudflareZones } from "@/hooks/queries/use-servers";
import { useIntegrations, useProviders } from "@/hooks/queries/use-integrations";
import { getProviderDisplayName } from "@/lib/integrations";
import { Label } from "@/components/ui/label";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SelectWrapItem } from "@/components/composed/select-wrap-item";
import { Spinner } from "@/components/ui/spinner";
import { Switch } from "@/components/ui/switch";

/**
 * Reusable Cloudflare zero-trust tunnel cluster shared by the provider and
 * custom server dialogs. The host form owns the `{ enabled, cfIntegrationId,
 * zoneId, zoneName, sshSubdomain }` values (see `tunnelDefaultValues`); this
 * group renders the toggle + account/domain/subdomain fields and resolves the
 * Cloudflare data internally. `zoneName` is persisted alongside `zoneId` so the
 * parent can build the tunnel params via `tunnelFromValues` without re-querying.
 */
export const TunnelFieldGroup = withFieldGroup({
  defaultValues: tunnelDefaultValues,
  // `active` gates the integrations query to when the host dialog is open,
  // matching the previous hook's behavior regardless of dialog mount strategy.
  props: { active: false },
  render: function Render({ group, active }) {
    const { t } = useTranslation();
    const { data: providers = [] } = useProviders();
    const { data: allIntegrations = [] } = useIntegrations(active);
    const cfIntegrations = allIntegrations.filter((i) => i.provider === "cloudflare");

    const enabled = useStore(group.store, (s) => s.values.enabled);
    const cfIntegrationId = useStore(group.store, (s) => s.values.cfIntegrationId);
    const zoneId = useStore(group.store, (s) => s.values.zoneId);
    const sshSubdomain = useStore(group.store, (s) => s.values.sshSubdomain);

    const zoneQuery = useCloudflareZones(active && enabled ? cfIntegrationId : "");
    const { data: zones = [], isLoading: isLoadingZones } = zoneQuery;

    // Auto-select when only one Cloudflare integration (once the tunnel is on).
    useEffect(() => {
      if (enabled && cfIntegrations.length === 1 && !cfIntegrationId) {
        group.setFieldValue("cfIntegrationId", cfIntegrations[0].id);
      }
    }, [enabled, cfIntegrations, cfIntegrationId, group]);

    const cfIntegrationOptions = cfIntegrations.map((i) => ({
      value: i.id,
      label: getProviderDisplayName(providers, i.provider),
    }));
    const zoneOptions = zones.map((z) => ({ value: z.id, label: z.name }));
    const selectedZone = zones.find((z) => z.id === zoneId);
    const zoneName = useStore(group.store, (s) => s.values.zoneName);
    // Never submit an old zone after its account or DNS record disappears.
    useEffect(() => {
      if (!active || !enabled) return;
      const missing =
        cfIntegrationId && !cfIntegrations.some((item) => item.id === cfIntegrationId);
      if (missing) group.setFieldValue("cfIntegrationId", "");
      if (zoneId && (missing || !zoneQuery.isSuccess || selectedZone?.name !== zoneName)) {
        group.setFieldValue("zoneId", "");
        group.setFieldValue("zoneName", "");
      }
    }, [
      active,
      enabled,
      cfIntegrationId,
      cfIntegrations,
      group,
      zoneId,
      zoneName,
      selectedZone,
      zoneQuery.isSuccess,
    ]);

    const sshHostname =
      selectedZone && sshSubdomain.trim() ? `${sshSubdomain.trim()}.${selectedZone.name}` : "";

    return (
      <div className="flex flex-col gap-3 rounded-md border p-3">
        <div className="flex items-start justify-between gap-3">
          <div className="flex flex-col gap-0.5">
            <Label htmlFor="tunnel-enabled">{t("Cloudflare tunnel")}</Label>
            <p className="text-muted-foreground text-xs">
              {t(
                "Zero-trust SSH access. Closes all public ports: the server is reached only through the tunnel.",
              )}
            </p>
          </div>
          <group.AppField
            name="enabled"
            children={(field) => (
              <Switch
                id="tunnel-enabled"
                checked={field.state.value}
                onCheckedChange={field.handleChange}
                disabled={!enabled && cfIntegrations.length === 0}
              />
            )}
          />
        </div>

        {cfIntegrations.length === 0 && (
          <p className="text-muted-foreground text-xs">
            {t("Add a Cloudflare integration to enable tunnel access.")}
          </p>
        )}

        {enabled && cfIntegrations.length > 0 && (
          <div className="flex flex-col gap-3">
            {/* Cloudflare account */}
            <group.AppField
              name="cfIntegrationId"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="tunnel-account">{t("Cloudflare account")}</Label>
                  <Select
                    value={field.state.value}
                    onValueChange={(v) => {
                      if (!v) return;
                      field.handleChange(v);
                      // Reset the zone when the Cloudflare integration changes.
                      group.setFieldValue("zoneId", "");
                      group.setFieldValue("zoneName", "");
                    }}
                    items={cfIntegrationOptions}
                  >
                    <SelectTrigger id="tunnel-account" className="w-full">
                      <SelectValue
                        className="!block min-w-0 truncate"
                        placeholder={t("Select a Cloudflare account")}
                      />
                    </SelectTrigger>
                    <SelectContent>
                      {cfIntegrationOptions.map((opt) => (
                        <SelectWrapItem key={opt.value} value={opt.value}>
                          {opt.label}
                        </SelectWrapItem>
                      ))}
                    </SelectContent>
                  </Select>
                </div>
              )}
            />

            {/* Zone */}
            <group.AppField
              name="zoneId"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="tunnel-zone">{t("Domain")}</Label>
                  {isLoadingZones ? (
                    <div
                      role="status"
                      className="text-muted-foreground flex items-center gap-2 text-sm"
                    >
                      <Spinner className="size-4" />
                      {t("Loading domains...")}
                    </div>
                  ) : zoneQuery.isError ? (
                    <OptionsError label={t("Domain")} retry={zoneQuery.refetch} />
                  ) : cfIntegrationId && zones.length === 0 ? (
                    <p role="status" className="text-xs text-muted-foreground">
                      {t("No domains available.")}
                    </p>
                  ) : (
                    <Select
                      value={field.state.value}
                      onValueChange={(v) => {
                        if (!v) return;
                        field.handleChange(v);
                        group.setFieldValue("zoneName", zones.find((z) => z.id === v)?.name ?? "");
                      }}
                      disabled={zones.length === 0}
                      items={zoneOptions}
                    >
                      <SelectTrigger id="tunnel-zone" className="w-full">
                        <SelectValue
                          className="!block min-w-0 truncate"
                          placeholder={t("Select a domain")}
                        />
                      </SelectTrigger>
                      <SelectContent>
                        {zoneOptions.map((opt) => (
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

            {/* Subdomain */}
            <group.AppField
              name="sshSubdomain"
              children={(field) => (
                <div className="flex flex-col gap-1.5">
                  <Label htmlFor="tunnel-subdomain">{t("SSH subdomain")}</Label>
                  <Input
                    id="tunnel-subdomain"
                    value={field.state.value}
                    onChange={(e) => field.handleChange(e.target.value)}
                    placeholder="ssh"
                  />
                  {sshHostname && (
                    <p className="text-muted-foreground text-xs">
                      {t("SSH hostname")}:{" "}
                      <span className="font-mono [overflow-wrap:anywhere]">{sshHostname}</span>
                    </p>
                  )}
                </div>
              )}
            />
          </div>
        )}
      </div>
    );
  },
});
