import { useState } from "react";
import { error } from "@tauri-apps/plugin-log";
import { useTranslation } from "react-i18next";
import { Download, FolderArchive, Loader2 } from "lucide-react";

import { FormError } from "@/components/ui/form-error";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { exportUserBlob } from "@/lib/api";

export function UserBlobExportCard() {
  const { t } = useTranslation();
  const [status, setStatus] = useState<"idle" | "exporting" | "saved" | "failed">("idle");
  const isExporting = status === "exporting";

  const handleExport = async () => {
    setStatus("exporting");
    try {
      const file = await exportUserBlob();
      setStatus(file ? "saved" : "idle");
    } catch (err) {
      void error(`Failed to export user blob: ${err}`);
      setStatus("failed");
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <FolderArchive className="size-4" />
          {t("Export your data")}
        </CardTitle>
        <CardDescription>
          {t(
            "Export your data file containing your teams list to back it up or transfer it to another device.",
          )}
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-2">
        <Button onClick={handleExport} disabled={isExporting} variant="outline">
          {isExporting ? (
            <Loader2 className="mr-2 size-4 animate-spin" />
          ) : (
            <Download className="mr-2 size-4" />
          )}
          {t("Export")}
        </Button>
        {status === "failed" && <FormError message={t("Failed to export data.")} />}
        {status === "saved" && (
          <p role="status" className="text-sm text-success">
            {t("Data exported.")}
          </p>
        )}
      </CardContent>
    </Card>
  );
}
