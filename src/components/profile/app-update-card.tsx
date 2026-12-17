import { useTranslation } from "react-i18next";
import { Check, Download, Loader2, RefreshCw, RotateCcw } from "lucide-react";
import { useQuery } from "@tanstack/react-query";

import { Button } from "@/components/ui/button";
import { FormError } from "@/components/ui/form-error";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Progress, ProgressLabel, ProgressValue } from "@/components/ui/progress";
import { useUpdaterStore } from "@/stores/updater";
import { appQueries } from "@/lib/queries/app";

export function AppUpdateCard() {
  const { t } = useTranslation();
  const status = useUpdaterStore((s) => s.status);
  const currentVersion = useUpdaterStore((s) => s.currentVersion);
  const availableVersion = useUpdaterStore((s) => s.availableVersion);
  const progress = useUpdaterStore((s) => s.progress);
  const failedStep = useUpdaterStore((s) => s.failedStep);
  const checkForUpdates = useUpdaterStore((s) => s.checkForUpdates);
  const startDownload = useUpdaterStore((s) => s.startDownload);
  const install = useUpdaterStore((s) => s.install);
  const { data: appVersion } = useQuery(appQueries.version());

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
          <div className="flex flex-wrap items-center gap-3">
            <span role="status" className="flex items-center gap-1.5 text-sm text-success">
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
              {availableVersion &&
                t("Version {{version}} available", { version: availableVersion })}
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
              <ProgressValue>{() => `${progressPercent}%`}</ProgressValue>
            )}
          </Progress>
        )}

        {status === "ready-to-install" && (
          <div className="space-y-2">
            <p className="text-sm">
              {availableVersion &&
                t("Update ready: version {{version}}", { version: availableVersion })}
            </p>
            <Button onClick={install}>
              <RotateCcw className="mr-2 size-4" />
              {t("Install & Restart")}
            </Button>
          </div>
        )}

        {status === "installing" && (
          <Button disabled>
            <Loader2 className="mr-2 size-4 animate-spin" />
            <span role="status">{t("Installing...")}</span>
          </Button>
        )}

        {status === "error" && (
          <div className="space-y-2">
            <FormError
              message={
                failedStep === "download"
                  ? t("Could not download the update.")
                  : failedStep === "install"
                    ? t("Could not finish installing the update.")
                    : t("Could not check for updates. Please try again later.")
              }
            />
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
