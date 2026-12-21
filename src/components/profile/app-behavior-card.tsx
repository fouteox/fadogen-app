import { useTranslation } from "react-i18next";
import { Settings2 } from "lucide-react";
import { useQuery } from "@tanstack/react-query";

import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { FormError } from "@/components/ui/form-error";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useSettings, useUpdateSettings, useToggleAutostart } from "@/hooks/queries/use-settings";
import { autostartQueries } from "@/lib/queries/autostart";

export function AppBehaviorCard() {
  const { t } = useTranslation();
  const { data: settings } = useSettings();
  const updateSettings = useUpdateSettings();
  const toggleAutostart = useToggleAutostart();
  const startup = useQuery(autostartQueries.isEnabled());
  const busy = updateSettings.isPending || toggleAutostart.isPending;

  if (!settings) return null;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Settings2 className="size-4" />
          {t("App Behavior")}
        </CardTitle>
        <CardDescription>{t("Configure how the app starts and runs")}</CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="flex items-center justify-between">
          <Label htmlFor="minimize-on-startup">{t("Minimize on startup")}</Label>
          <Switch
            id="minimize-on-startup"
            disabled={busy}
            checked={settings.minimizeOnStartup}
            onCheckedChange={(checked) => updateSettings.mutate({ minimizeOnStartup: checked })}
          />
        </div>
        <div className="flex items-center justify-between">
          <Label htmlFor="launch-at-login">{t("Launch at login")}</Label>
          <Switch
            id="launch-at-login"
            disabled={busy || !startup.isSuccess}
            checked={startup.data ?? false}
            onCheckedChange={(checked) => toggleAutostart.mutate(checked)}
          />
        </div>
        {startup.isError && (
          <button className="text-sm underline" onClick={() => startup.refetch()}>
            {t("Retry")}
          </button>
        )}
        {(updateSettings.isError || toggleAutostart.isError) && (
          <FormError message={t("Failed to save")} />
        )}
      </CardContent>
    </Card>
  );
}
