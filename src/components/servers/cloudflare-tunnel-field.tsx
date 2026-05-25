import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useCloudflareZones } from "@/hooks/queries/use-servers";
import { useIntegrations, useProviders } from "@/hooks/queries/use-integrations";
import { getProviderDisplayName } from "@/lib/integrations";
import type { IntegrationType, TunnelConfigParams } from "@/types";
import { Label } from "@/components/ui/label";
import { Input } from "@/components/ui/input";
import { Select, SelectContent, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SelectWrapItem } from "@/components/composed/select-wrap-item";
import { Spinner } from "@/components/ui/spinner";
import { Switch } from "@/components/ui/switch";

/**
 * Owns the state for the optional Cloudflare zero-trust tunnel a server can be
 * provisioned with. Shared by the provider and custom server dialogs.
 *
 * `active` gates the integrations query to when the dialog is open. The returned
 * `tunnel` is ready to pass to the add-server mutation, `incomplete` gates the
 * submit button, and `reset` clears the fields on dialog close.
 */
export function useCloudflareTunnelField(active: boolean) {
  const [enabled, setEnabled] = useState(false);
  const [cfIntegrationId, setCfIntegrationId] = useState("");
  const [zoneId, setZoneId] = useState("");
  const [sshSubdomain, setSshSubdomain] = useState("ssh");

  const { data: allIntegrations = [] } = useIntegrations(active);
  const cfIntegrations = allIntegrations.filter((i) => i.provider === "cloudflare");

  const { data: zones = [], isLoading: isLoadingZones } = useCloudflareZones(
    enabled ? cfIntegrationId : "",
  );

  // Auto-select when only one Cloudflare integration (once the tunnel is on).
  useEffect(() => {
    if (enabled && cfIntegrations.length === 1 && !cfIntegrationId) {
      setCfIntegrationId(cfIntegrations[0].id);
    }
  }, [enabled, cfIntegrations, cfIntegrationId]);

  // Reset the zone when the Cloudflare integration changes.
  useEffect(() => {
    setZoneId("");
  }, [cfIntegrationId]);

  const selectedZone = zones.find((z) => z.id === zoneId);
  const tunnel: TunnelConfigParams | null =
    enabled && selectedZone && sshSubdomain.trim()
      ? {
          integrationId: cfIntegrationId,
          zoneId,
          zoneName: selectedZone.name,
          sshSubdomain: sshSubdomain.trim(),
        }
      : null;
  const incomplete = enabled && (!cfIntegrationId || !zoneId || !sshSubdomain.trim());

  function reset() {
    setEnabled(false);
    setCfIntegrationId("");
    setZoneId("");
    setSshSubdomain("ssh");
  }

  return {
    enabled,
    setEnabled,
    cfIntegrationId,
    setCfIntegrationId,
    zoneId,
    setZoneId,
    sshSubdomain,
    setSshSubdomain,
    cfIntegrations,
    zones,
    isLoadingZones,
    selectedZone,
    tunnel,
    incomplete,
    reset,
  };
}

export type CloudflareTunnelFieldState = ReturnType<typeof useCloudflareTunnelField>;

/** Renders the Cloudflare tunnel toggle + account/domain/subdomain inputs. */
export function CloudflareTunnelField({ field }: { field: CloudflareTunnelFieldState }) {
  const { t } = useTranslation();
  const { data: providers = [] } = useProviders();
  const {
    enabled,
    setEnabled,
    cfIntegrationId,
    setCfIntegrationId,
    zoneId,
    setZoneId,
    sshSubdomain,
    setSshSubdomain,
    cfIntegrations,
    zones,
    isLoadingZones,
    selectedZone,
  } = field;

  const cfIntegrationOptions = cfIntegrations.map((i) => ({
    value: i.id,
    label: getProviderDisplayName(providers, i.provider as IntegrationType),
  }));
  const zoneOptions = zones.map((z) => ({ value: z.id, label: z.name }));
  const sshHostname =
    selectedZone && sshSubdomain.trim() ? `${sshSubdomain.trim()}.${selectedZone.name}` : "";

  return (
    <div className="flex flex-col gap-3 rounded-md border p-3">
      <div className="flex items-start justify-between gap-3">
        <div className="flex flex-col gap-0.5">
          <Label htmlFor="tunnel-enabled">{t("Cloudflare tunnel")}</Label>
          <p className="text-muted-foreground text-xs">
            {t(
              "Zero-trust SSH access. Closes all public ports — the server is reached only through the tunnel.",
            )}
          </p>
        </div>
        <Switch
          id="tunnel-enabled"
          checked={enabled}
          onCheckedChange={setEnabled}
          disabled={cfIntegrations.length === 0}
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
          <div className="flex flex-col gap-1.5">
            <Label>{t("Cloudflare account")}</Label>
            <Select
              value={cfIntegrationId}
              onValueChange={(v) => v && setCfIntegrationId(v)}
              items={cfIntegrationOptions}
            >
              <SelectTrigger className="w-full">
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

          {/* Zone */}
          <div className="flex flex-col gap-1.5">
            <Label>{t("Domain")}</Label>
            {isLoadingZones ? (
              <div className="text-muted-foreground flex items-center gap-2 text-sm">
                <Spinner className="size-4" />
                {t("Loading domains...")}
              </div>
            ) : (
              <Select
                value={zoneId}
                onValueChange={(v) => v && setZoneId(v)}
                disabled={zones.length === 0}
                items={zoneOptions}
              >
                <SelectTrigger className="w-full">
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

          {/* Subdomain */}
          <div className="flex flex-col gap-1.5">
            <Label htmlFor="tunnel-subdomain">{t("SSH subdomain")}</Label>
            <Input
              id="tunnel-subdomain"
              value={sshSubdomain}
              onChange={(e) => setSshSubdomain(e.target.value)}
              placeholder="ssh"
            />
            {sshHostname && (
              <p className="text-muted-foreground text-xs">
                {t("SSH hostname")}: <span className="font-mono">{sshHostname}</span>
              </p>
            )}
          </div>
        </div>
      )}
    </div>
  );
}
