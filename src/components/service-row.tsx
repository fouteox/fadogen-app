import { useTranslation } from "react-i18next";
import { ArrowDownCircle, ChevronRight } from "lucide-react";
import { GlassIconButton } from "@/components/glass-icon-button";
import { Badge } from "@/components/ui/badge";
import { Progress } from "@/components/ui/progress";
import { useServiceOpsStore } from "@/stores/service-operations";
import { cn } from "@/lib/utils";
import {
  getServiceStatusLabel,
  getServiceStatusBadgeClasses,
  getServiceStatusBadgeVariant,
  getSupportBadge,
  getUpdateLabel,
  isServiceBusy,
  isTransientStatus,
} from "@/lib/service-status";
import type { ServiceVersionInfo } from "@/types";

interface ServiceRowProps {
  service: ServiceVersionInfo;
  onUpdate: () => void;
  onClick: () => void;
}

export function ServiceRow({ service, onUpdate, onClick }: ServiceRowProps) {
  const downloadProgress = useServiceOpsStore((s) => s.downloadProgress[service.id] ?? null);
  const isBusy = useServiceOpsStore((s) =>
    isServiceBusy({
      status: service.status,
      operating: s.operatingServices.has(service.id),
      projectGenerating: s.projectGenerating,
    }),
  );
  const { t } = useTranslation();
  const supportBadge = getSupportBadge(t, service.support);
  const isInstalling = isTransientStatus(service.status);
  const isDownloading = downloadProgress !== null;

  return (
    <div
      className={cn(
        "relative flex items-center justify-between gap-3 rounded-lg border px-4 py-2 min-h-14 hover:bg-muted/50 transition-colors",
        isInstalling && "opacity-80",
      )}
    >
      {/* Full-row overlay button carries the navigation click and keyboard
          focus, so the row is reachable without an interactive role on a div.
          The update button sits above it (pointer-events) and is never nested
          inside another interactive element. */}
      <button
        type="button"
        onClick={onClick}
        aria-label={t("Open {{name}}", { name: `${service.displayName} ${service.major}` })}
        className="absolute inset-0 cursor-pointer rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      />

      <div className="pointer-events-none relative z-10 flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
        <span className="text-sm font-medium">
          {service.displayName} {service.major}
        </span>
        <Badge
          variant={getServiceStatusBadgeVariant(service.status)}
          className={getServiceStatusBadgeClasses(service.status, isInstalling)}
        >
          {getServiceStatusLabel(service.status)}
        </Badge>
        <span className="font-mono text-xs text-muted-foreground">
          {t("Port")} {service.port}
        </span>
        {supportBadge !== null && (
          <Badge variant="outline" className="border-warning/40 text-warning">
            {supportBadge}
          </Badge>
        )}
        {service.updateAvailable && !isInstalling && (
          <span className="text-xs italic text-muted-foreground">
            {getUpdateLabel(t, service.minor, service.latestMinor)}
          </span>
        )}
      </div>

      <div className="pointer-events-none relative z-10 flex items-center gap-2">
        {isInstalling || isDownloading ? (
          <Progress
            aria-label={isDownloading ? t("Downloading...") : getServiceStatusLabel(service.status)}
            value={isDownloading ? downloadProgress.percentage : null}
            className={cn(
              "w-32",
              !isDownloading &&
                "**:data-[slot=progress-indicator]:bg-blue-500 **:data-[slot=progress-indicator]:animate-pulse",
            )}
          />
        ) : (
          <>
            {service.updateAvailable && (
              <GlassIconButton
                onClick={onUpdate}
                disabled={isBusy}
                title={t("Update")}
                className="pointer-events-auto"
              >
                <ArrowDownCircle className="size-4 text-warning" />
              </GlassIconButton>
            )}
            <ChevronRight className="size-4 text-muted-foreground" />
          </>
        )}
      </div>
    </div>
  );
}
