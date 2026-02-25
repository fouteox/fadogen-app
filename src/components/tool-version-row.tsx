import { useTranslation } from "react-i18next";
import { Download, Loader2, Trash2, Star, ArrowDownCircle } from "lucide-react";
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
  isOperating: boolean;
  onDownload: () => void;
  onUpdate: () => void;
  onRemove?: () => void;
  onSetDefault?: () => void;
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
  isOperating,
  onDownload,
  onUpdate,
  onRemove,
  onSetDefault,
  extraActions,
}: ToolVersionRowProps) {
  const { t } = useTranslation();
  const canRemove = onRemove && isInstalled && !isDefault;

  return (
    <div className="flex items-center justify-between rounded-lg border p-4 h-14">
      <div className="flex items-center gap-3">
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

      <div className="flex items-center gap-2">
        {installPhase === "downloading" && downloadProgress ? (
          <Progress value={downloadProgress.percentage} className="w-32" />
        ) : installPhase ? (
          <>
            <Loader2 className="size-4 animate-spin text-muted-foreground" />
            <span className="text-sm text-muted-foreground">
              {getInstallPhaseLabel(installPhase)}
            </span>
          </>
        ) : downloadProgress ? (
          <Progress value={downloadProgress.percentage} className="w-32" />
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
