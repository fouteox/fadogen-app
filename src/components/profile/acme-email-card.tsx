import { FormError } from "@/components/ui/form-error";
import { useState, useEffect } from "react";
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
  const [invalid, setInvalid] = useState(false);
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

          children={(field) => (
            <>
              <Label htmlFor="acme-email">{t("ACME email")}</Label>
              <Input
                id="acme-email"
                type="email"
                placeholder="you@example.com"
                value={field.state.value}
                disabled={updateSettings.isPending}
                aria-invalid={invalid}
                aria-describedby={invalid ? "acme-email-error" : undefined}
                onChange={(e) => {
                  setInvalid(false);
                  field.handleChange(e.target.value);
                }}
                onBlur={(e) => {
                  field.handleBlur();
                  if (!e.currentTarget.validity.valid) {
                    setInvalid(true);
                    return;
                  }
                  const next = e.currentTarget.value.trim() || null;
                  if (next !== (settings.acmeEmail ?? null))
                    updateSettings.mutate({ acmeEmail: next });
                }}
              />
              {invalid ? (
                <p role="alert" id="acme-email-error" className="text-sm text-destructive">
                  {t("Please enter a valid email address.")}
                </p>
              ) : (
                updateSettings.isError && <FormError message={t("Failed to save")} />
              )}
            </>
          )}
        />
      </CardContent>
    </Card>
  );
}
