import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Download, Loader2, RefreshCw } from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { toast } from "sonner";

import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { checkForUpdatesManual } from "@/lib/updater";

export function AppUpdateCard() {
  const { t } = useTranslation();
  const [isChecking, setIsChecking] = useState(false);
  const [version, setVersion] = useState<string>();

  useEffect(() => {
    getVersion().then(setVersion);
  }, []);

  const handleCheck = async () => {
    setIsChecking(true);
    try {
      const result = await checkForUpdatesManual();
      if (result.status === "up-to-date") {
        toast.success(t("You're up to date!"));
      } else if (result.status === "error") {
        toast.error(t("Failed to check for updates"));
      }
    } finally {
      setIsChecking(false);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <Download className="size-4" />
          {t("App Updates")}
        </CardTitle>
        <CardDescription>
          {version && t("Current version: {{version}}", { version })}
        </CardDescription>
      </CardHeader>
      <CardContent>
        <Button onClick={handleCheck} disabled={isChecking} variant="outline">
          {isChecking ? (
            <Loader2 className="mr-2 size-4 animate-spin" />
          ) : (
            <RefreshCw className="mr-2 size-4" />
          )}
          {t("Check for updates")}
        </Button>
      </CardContent>
    </Card>
  );
}
