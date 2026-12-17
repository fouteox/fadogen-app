import { useTranslation } from "react-i18next";
import { Loader2 } from "lucide-react";
import { Progress } from "@/components/ui/progress";
import { getInstallPhaseLabel } from "@/lib/service-status";
import type { InstallPhase } from "@/bindings";

interface InstallProgressProps {
  downloadProgress: { percentage: number } | null;
  installPhase?: InstallPhase | null;
  isOperating?: boolean;
  isInstalled?: boolean;
}

export function InstallProgress({
  downloadProgress,
  installPhase,
  isOperating,
  isInstalled,
}: InstallProgressProps) {
  const { t } = useTranslation();

  if (installPhase === "downloading" && downloadProgress) {
    return <DownloadProgressCard percentage={downloadProgress.percentage} />;
  }

  if (installPhase) {
    return (
      <div
        role="status"
        className="flex items-center gap-2 rounded-lg border p-4 text-sm text-muted-foreground"
      >
        <Loader2 className="size-4 animate-spin" />
        <span>{getInstallPhaseLabel(installPhase)}</span>
      </div>
    );
  }

  if (downloadProgress) {
    return <DownloadProgressCard percentage={downloadProgress.percentage} />;
  }

  if (isOperating && !isInstalled) {
    return (
      <div
        role="status"
        className="flex items-center gap-2 rounded-lg border p-4 text-sm text-muted-foreground"
      >
        <Loader2 className="size-4 animate-spin" />
        <span>{t("Installation in progress...")}</span>
      </div>
    );
  }

  return null;
}

function DownloadProgressCard({ percentage }: { percentage: number }) {
  const { t } = useTranslation();
  return (
    <div className="rounded-lg border p-4 space-y-2">
      <div className="flex justify-between text-sm text-muted-foreground">
        <span>{t("Downloading...")}</span>
        <span>{percentage}%</span>
      </div>
      <Progress aria-label={t("Downloading...")} value={percentage} />
    </div>
  );
}
