import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, Download, Loader2, RefreshCw, RotateCcw } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";

import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Progress, ProgressLabel, ProgressValue } from "@/components/ui/progress";
import { useUpdaterStore } from "@/stores/updater";

export function AppUpdateCard() {
  const { t } = useTranslation();
  const status = useUpdaterStore((s) => s.status);
  const currentVersion = useUpdaterStore((s) => s.currentVersion);
  const availableVersion = useUpdaterStore((s) => s.availableVersion);
  const progress = useUpdaterStore((s) => s.progress);
  const error = useUpdaterStore((s) => s.error);
  const checkForUpdates = useUpdaterStore((s) => s.checkForUpdates);
  const startDownload = useUpdaterStore((s) => s.startDownload);
  const install = useUpdaterStore((s) => s.install);
  const [appVersion, setAppVersion] = useState<string>();

  useEffect(() => {
    getVersion().then(setAppVersion);
  }, []);

  const displayVersion = currentVersion ?? appVersion;

  const progressPercent =
    progress?.contentLength && progress.contentLength > 0
      ? Math.round((progress.downloaded / progress.contentLength) * 100)
      : null;

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Download className="size-4" />
          {t("App Updates")}
        </CardTitle>
        <CardDescription>
          {displayVersion && t("Current version: {{version}}", { version: displayVersion })}
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-3">
        {status === "idle" && (
          <Button onClick={checkForUpdates} variant="outline">
            <RefreshCw className="mr-2 size-4" />
            {t("Check for updates")}
          </Button>
        )}

        {status === "checking" && (
          <Button disabled variant="outline">
            <Loader2 className="mr-2 size-4 animate-spin" />
            {t("Checking...")}
          </Button>
        )}

        {status === "up-to-date" && (
          <div className="flex items-center gap-3">
            <span className="flex items-center gap-1.5 text-sm text-green-600 dark:text-green-400">
              <Check className="size-4" />
              {t("You're up to date!")}
            </span>
            <Button onClick={checkForUpdates} variant="ghost" size="sm">
              {t("Check again")}
            </Button>
          </div>
        )}

        {status === "update-available" && (
          <div className="space-y-2">
            <p className="text-sm">
              {t("Version {{version}} available", { version: availableVersion })}
            </p>
            <Button onClick={startDownload}>
              <Download className="mr-2 size-4" />
              {t("Download")}
            </Button>
          </div>
        )}

        {status === "downloading" && (
          <Progress value={progressPercent ?? null}>
            <ProgressLabel>{t("Downloading update...")}</ProgressLabel>
            {progressPercent !== null && (
              <ProgressValue>
                {() => `${progressPercent}%`}
              </ProgressValue>
            )}
          </Progress>
        )}

        {status === "ready-to-install" && (
          <div className="space-y-2">
            <p className="text-sm">
              {t("Update ready — version {{version}}", { version: availableVersion })}
            </p>
            <Button onClick={install}>
              <RotateCcw className="mr-2 size-4" />
              {t("Install & Restart")}
            </Button>
          </div>
        )}

        {status === "error" && (
          <div className="space-y-2">
            <p className="text-sm text-destructive">{error}</p>
            <Button onClick={checkForUpdates} variant="outline">
              <RefreshCw className="mr-2 size-4" />
              {t("Try again")}
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  );
}
