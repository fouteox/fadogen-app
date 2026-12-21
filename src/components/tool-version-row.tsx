import { useTranslation } from "react-i18next";
import { Download, Loader2, Trash2, Star, StarOff, ArrowDownCircle } from "lucide-react";
import type { InstallPhase } from "@/bindings";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Badge } from "@/components/ui/badge";
import { Progress } from "@/components/ui/progress";
import { getInstallPhaseLabel } from "@/lib/service-status";
import { cn } from "@/lib/utils";

interface ToolVersionRowProps {
  label: string;
  isInstalled: boolean;
  isDefault: boolean;
  updateAvailable: boolean;
  updateInfo?: string;
  badges?: { label: string; variant: "default" | "secondary" | "destructive" }[];
  downloadProgress: { percentage: number } | null;
  installPhase?: InstallPhase | null;
  /** Shown with a spinner while an operation without phases waits on its tool. */
  busyLabel?: string | null;
  isOperating: boolean;
  onDownload: () => void;
  onUpdate: () => void;
  onRemove?: () => void;
  onSetDefault?: () => void;
  onUnsetDefault?: () => void;
  extraActions?: React.ReactNode;
}

export function ToolVersionRow({
  label,
  isInstalled,
  isDefault,
  updateAvailable,
  updateInfo,
  badges,
  downloadProgress,
  installPhase,
  busyLabel,
  isOperating,
  onDownload,
  onUpdate,
  onRemove,
  onSetDefault,
  onUnsetDefault,
  extraActions,
}: ToolVersionRowProps) {
  const { t } = useTranslation();
  const canRemove = !!onRemove && isInstalled;
  const statusLabel = installPhase ? getInstallPhaseLabel(installPhase) : busyLabel;

  return (
    <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border px-4 py-2 min-h-14">
      <div className="flex flex-wrap items-center gap-3">
        <span className={cn("font-mono font-medium", !isInstalled && "text-muted-foreground")}>
          {label}
        </span>
        {updateAvailable && updateInfo && (
          <span className="text-xs italic text-muted-foreground">({updateInfo})</span>
        )}
        {isDefault && <Badge>{t("Default")}</Badge>}
        {badges?.map((badge) => (
          <Badge key={badge.label} variant={badge.variant}>
            {badge.label}
          </Badge>
        ))}
      </div>

      <div className="flex flex-wrap items-center gap-2">
        {installPhase === "downloading" && downloadProgress ? (
          <Progress
            aria-label={t("Downloading...") + " " + label}
            value={downloadProgress.percentage}
            className="w-32"
          />
        ) : statusLabel ? (
          <>
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
            <span className="text-sm text-muted-foreground">{statusLabel}</span>
          </>
        ) : downloadProgress ? (
          <Progress
            aria-label={t("Downloading...") + " " + label}
            value={downloadProgress.percentage}
            className="w-32"
          />
        ) : isInstalled ? (
          <>
            {updateAvailable && (
              <GlassIconButton onClick={onUpdate} disabled={isOperating} title={t("Update")}>
                <ArrowDownCircle className="size-4 text-warning" />
              </GlassIconButton>
            )}
            {extraActions}
            {onSetDefault && !isDefault && (
              <GlassIconButton
                onClick={onSetDefault}
                disabled={isOperating}
                title={t("Set as default")}
              >
                <Star className="size-4" />
              </GlassIconButton>
            )}
            {onUnsetDefault && isDefault && (
              <GlassIconButton
                onClick={onUnsetDefault}
                disabled={isOperating}
                title={t("Clear default")}
              >
                <StarOff className="size-4" />
              </GlassIconButton>
            )}
            {canRemove && (
              <GlassIconButton onClick={onRemove} disabled={isOperating} title={t("Remove")}>
                <Trash2 className="size-4" />
              </GlassIconButton>
            )}
          </>
        ) : (
          <GlassIconButton onClick={onDownload} disabled={isOperating} title={t("Install")}>
            <Download className="size-4" />
          </GlassIconButton>
        )}
      </div>
    </div>
  );
}
