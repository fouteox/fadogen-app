import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { ShieldCheck } from "lucide-react";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useAppForm } from "@/hooks/form";
import { useSettings, useUpdateSettings } from "@/hooks/queries/use-settings";

/**
 * Global Let's Encrypt (ACME) email used when deployed sites obtain
 * certificates via the DNS-01 challenge (site deployment flow). Persisted on
 * blur when changed.
 */
export function AcmeEmailCard() {
  const { t } = useTranslation();
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();

  const form = useAppForm({
    defaultValues: { acmeEmail: settings?.acmeEmail ?? "" },
  });

  // Keep the field in sync as settings load or change elsewhere.
  useEffect(() => {
    form.reset({ acmeEmail: settings?.acmeEmail ?? "" });
  }, [settings?.acmeEmail, form]);

  if (!settings) return null;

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
        <form.AppField
          name="acmeEmail"
          listeners={{
            onBlur: ({ value }) => {
              const trimmed = value.trim();
              const next = trimmed === "" ? null : trimmed;
              if (next !== (settings.acmeEmail ?? null)) {
                updateSettings.mutate({ acmeEmail: next });
              }
            },
          }}
          children={(field) => (
            <>
              <Label htmlFor="acme-email">{t("ACME email")}</Label>
              <Input
                id="acme-email"
                type="email"
                placeholder="you@example.com"
                value={field.state.value}
                onChange={(e) => field.handleChange(e.target.value)}
                onBlur={field.handleBlur}
              />
            </>
          )}
        />
      </CardContent>
    </Card>
  );
}
