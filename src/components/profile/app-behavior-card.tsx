import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Settings2 } from "lucide-react";
import { enable, disable, isEnabled } from "@tauri-apps/plugin-autostart";

import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import { useSettingsStore } from "@/stores/settings";

export function AppBehaviorCard() {
  const { t } = useTranslation();
  const settings = useSettingsStore((state) => state.settings);
  const updateSettings = useSettingsStore((state) => state.updateSettings);
  const [autostart, setAutostart] = useState(false);

  useEffect(() => {
    isEnabled().then(setAutostart);
  }, []);

  const handleAutostart = async (checked: boolean) => {
    await (checked ? enable() : disable());
    setAutostart(checked);
    await updateSettings({ autostart: checked });
  };

  if (!settings) return null;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Settings2 className="size-4" />
          {t("App Behavior")}
        </CardTitle>
        <CardDescription>
          {t("Configure how the app starts and runs")}
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <div className="flex items-center justify-between">
          <Label htmlFor="minimize-on-startup">
            {t("Minimize on startup")}
          </Label>
          <Switch
            id="minimize-on-startup"
            checked={settings.minimizeOnStartup}
            onCheckedChange={(checked) => updateSettings({ minimizeOnStartup: checked })}
          />
        </div>
        <div className="flex items-center justify-between">
          <Label htmlFor="launch-at-login">{t("Launch at login")}</Label>
          <Switch
            id="launch-at-login"
            checked={autostart}
            onCheckedChange={handleAutostart}
          />
        </div>
      </CardContent>
    </Card>
  );
}
