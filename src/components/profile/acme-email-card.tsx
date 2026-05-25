import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ShieldCheck } from "lucide-react";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";

/**
 * Global Let's Encrypt (ACME) email used when a provisioned server's Traefik
 * obtains certificates via the DNS-01 challenge. Persisted on blur when changed.
 */
export function AcmeEmailCard() {
  const { t } = useTranslation();
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();
  const [value, setValue] = useState("");

  useEffect(() => {
    setValue(settings?.acmeEmail ?? "");
  }, [settings?.acmeEmail]);

  if (!settings) return null;

  function save() {
    const trimmed = value.trim();
    const next = trimmed === "" ? null : trimmed;
    if (next !== (settings?.acmeEmail ?? null)) {
      updateSettings.mutate({ acmeEmail: next });
    }
  }

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <ShieldCheck className="size-4" />
          {t("Server provisioning")}
        </CardTitle>
        <CardDescription>
          {t("Email used for Let's Encrypt certificates on provisioned servers (DNS challenge).")}
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-2">
        <Label htmlFor="acme-email">{t("ACME email")}</Label>
        <Input
          id="acme-email"
          type="email"
          placeholder="you@example.com"
          value={value}
          onChange={(e) => setValue(e.target.value)}
          onBlur={save}
        />
      </CardContent>
    </Card>
  );
}
