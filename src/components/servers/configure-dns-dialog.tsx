import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { events } from "@/bindings";
import { useConfigureServerDnsProvider } from "@/hooks/queries/use-servers";
import { useIntegrations, useProviders } from "@/hooks/queries/use-integrations";
import { useSettings } from "@/hooks/queries/use-settings";
import { useDialogReset } from "@/hooks/use-dialog-reset";
import { getProviderDisplayName } from "@/lib/integrations";
import { getErrorMessage } from "@/lib/utils";
import type { IntegrationType, Server } from "@/types";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { Label } from "@/components/ui/label";
import { Select, SelectContent, SelectTrigger, SelectValue } from "@/components/ui/select";
import { SelectWrapItem } from "@/components/composed/select-wrap-item";
import { LogsViewer } from "@/components/logs-viewer";

const MAX_LOG_LINES = 1000;

interface ConfigureDnsDialogProps {
  server: Server;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}

/**
 * Configures a Traefik DNS provider on a provisioned (non-tunnel) server so it
 * can issue Let's Encrypt certificates via the DNS-01 challenge. The provider is
 * the integration that hosts the domain's authoritative DNS.
 */
export function ConfigureDnsDialog({ server, open, onOpenChange }: ConfigureDnsDialogProps) {
  const { t } = useTranslation();
  const { data: providers = [] } = useProviders();
  const { data: allIntegrations = [] } = useIntegrations(open);
  const { data: settings } = useSettings();
  const configure = useConfigureServerDnsProvider();

  const [integrationId, setIntegrationId] = useState("");
  const [progress, setProgress] = useState("");
  const [logs, setLogs] = useState<string[]>([]);

  const dnsProviderTypes = providers
    .filter((p) => p.capabilities.includes("dns"))
    .map((p) => p.type);
  const dnsIntegrations = allIntegrations.filter((i) =>
    dnsProviderTypes.includes(i.provider as IntegrationType),
  );

  const running = configure.isPending;
  const acmeEmailSet = !!settings?.acmeEmail?.trim();
  const error = configure.error
    ? getErrorMessage(configure.error, t("Failed to configure the DNS provider"))
    : null;

  useDialogReset(open, () => {
    setIntegrationId("");
    setProgress("");
    setLogs([]);
    configure.reset();
  });

  // Stream progress + logs for this server while the dialog is open.
  useEffect(() => {
    if (!open) return;

    const unlistenProgress = events.provisioningProgress.listen((event) => {
      if (event.payload.serverId === server.id) {
        setProgress(event.payload.progress);
      }
    });
    const unlistenLog = events.provisioningLog.listen((event) => {
      if (event.payload.serverId === server.id) {
        setLogs((prev) => [...prev, event.payload.line].slice(-MAX_LOG_LINES));
      }
    });

    return () => {
      void unlistenProgress.then((fn) => fn());
      void unlistenLog.then((fn) => fn());
    };
  }, [open, server.id]);

  const integrationOptions = dnsIntegrations.map((i) => ({
    value: i.id,
    label: getProviderDisplayName(providers, i.provider as IntegrationType),
  }));

  const configuredProviders = server.traefikDnsProviders ?? [];

  function handleConfigure() {
    setProgress("");
    setLogs([]);
    configure.reset();
    configure.mutate({ serverId: server.id, integrationId });
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        showCloseButton={false}
        className="flex max-h-[calc(100%-2rem)] flex-col gap-0 sm:max-w-2xl"
      >
        <DialogHeader>
          <DialogTitle>{t("Configure DNS provider")}</DialogTitle>
          <DialogDescription>
            {t(
              "Let Traefik on {{name}} issue Let's Encrypt certificates via the DNS challenge of the domain's DNS host.",
              { name: server.name },
            )}
          </DialogDescription>
        </DialogHeader>

        <div className="mt-4 flex min-h-0 flex-1 flex-col gap-4">
          {configuredProviders.length > 0 && (
            <div className="flex flex-col gap-1.5">
              <Label>{t("Configured providers")}</Label>
              <div className="flex flex-wrap gap-1.5">
                {configuredProviders.map((code) => (
                  <Badge key={code} variant="secondary" className="text-[11px]">
                    {code}
                  </Badge>
                ))}
              </div>
            </div>
          )}

          <div className="flex flex-col gap-1.5">
            <Label>{t("DNS provider")}</Label>
            {dnsIntegrations.length === 0 ? (
              <p className="text-muted-foreground text-xs">
                {t("Add a DNS-capable integration (Cloudflare, DigitalOcean, …) first.")}
              </p>
            ) : (
              <Select
                value={integrationId}
                onValueChange={(v) => v && setIntegrationId(v)}
                items={integrationOptions}
                disabled={running}
              >
                <SelectTrigger className="w-full">
                  <SelectValue
                    className="!block min-w-0 truncate"
                    placeholder={t("Select the domain's DNS host")}
                  />
                </SelectTrigger>
                <SelectContent>
                  {integrationOptions.map((opt) => (
                    <SelectWrapItem key={opt.value} value={opt.value}>
                      {opt.label}
                    </SelectWrapItem>
                  ))}
                </SelectContent>
              </Select>
            )}
          </div>

          {!acmeEmailSet && (
            <p className="text-warning text-xs">
              {t("Set an ACME email in Settings before configuring a DNS provider.")}
            </p>
          )}

          {(running || progress) && (
            <p className="text-muted-foreground truncate text-sm" aria-live="polite">
              {progress || t("Starting...")}
            </p>
          )}

          {(logs.length > 0 || running) && (
            <LogsViewer logs={logs} title={t("Configuration logs")} />
          )}

          <FormError message={error} />
          {configure.isSuccess && (
            <p className="text-success text-sm">{t("DNS provider configured successfully.")}</p>
          )}
        </div>

        <DialogFooter className="mt-4">
          <Button
            variant="outline"
            type="button"
            onClick={() => onOpenChange(false)}
            disabled={running}
          >
            {t("Close")}
          </Button>
          <Button
            type="button"
            onClick={handleConfigure}
            disabled={running || !integrationId || !acmeEmailSet}
          >
            {t("Configure")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
