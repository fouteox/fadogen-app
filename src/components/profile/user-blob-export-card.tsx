import { useState } from "react";
import { Download, FolderArchive, Loader2 } from "lucide-react";

import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { exportUserBlob } from "@/lib/api";

export function UserBlobExportCard() {
  const [isExporting, setIsExporting] = useState(false);

  const handleExport = async () => {
    setIsExporting(true);
    try {
      await exportUserBlob();
    } catch (err) {
      console.error("Failed to export user blob:", err);
    } finally {
      setIsExporting(false);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2">
          <FolderArchive className="size-4" />
          Exporter vos données
        </CardTitle>
        <CardDescription>
          Exportez votre fichier de données contenant la liste de vos équipes
          pour le sauvegarder ou le transférer sur un autre appareil.
        </CardDescription>
      </CardHeader>
      <CardContent>
        <Button onClick={handleExport} disabled={isExporting} variant="outline">
          {isExporting ? (
            <Loader2 className="mr-2 size-4 animate-spin" />
          ) : (
            <Download className="mr-2 size-4" />
          )}
          Exporter
        </Button>
      </CardContent>
    </Card>
  );
}
