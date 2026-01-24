import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useCallback, useEffect } from "react";
import { Download, Trash2, Star, Loader2, AlertTriangle, RefreshCw, ArrowDownCircle } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { Badge } from "@/components/ui/badge";
import { usePhpStore } from "@/stores/php";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { cn } from "@/lib/utils";
import type { PhpVersion, DownloadProgress } from "@/types";

export const Route = createFileRoute("/php")({
  component: PhpPage,
});

function PhpPage() {
  const { t } = useTranslation();
  const {
    versions,
    isLoading,
    isRefreshing,
    isOperating,
    downloadProgress,
    error,
    initialize,
    refresh,
    download,
    update,
    remove,
    setDefault,
    setDownloadProgress,
    completeDownload,
  } = usePhpStore();

  useEffect(() => {
    initialize();
  }, [initialize]);

  // Listen for download progress events
  const handleProgress = useCallback(
    (progress: DownloadProgress) => {
      setDownloadProgress(progress);
    },
    [setDownloadProgress]
  );
  useTauriEvent<DownloadProgress>("php-download-progress", handleProgress);

  // Listen for download completion events
  const handleComplete = useCallback(() => {
    completeDownload();
  }, [completeDownload]);
  useTauriEvent<string>("php-download-complete", handleComplete);

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("PHP")}
        actions={
          <GlassIconButton
            onClick={refresh}
            disabled={isRefreshing || isOperating}
            title={t("Refresh")}
          >
            <RefreshCw className={cn("size-4", isRefreshing && "animate-spin")} />
          </GlassIconButton>
        }
      />
      <div className="flex-1 overflow-y-auto p-4">
        {error && (
          <div className="mb-4 flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{error}</span>
          </div>
        )}

        {isLoading ? (
          <div className="flex items-center gap-2 text-muted-foreground">
            <Loader2 className="size-4 animate-spin" />
            <span>{t("Loading...")}</span>
          </div>
        ) : (
          <div className="space-y-2">
            {versions.map((version) => (
              <VersionRow
                key={version.version}
                version={version}
                isOperating={isOperating}
                downloadProgress={
                  downloadProgress?.version === version.version
                    ? downloadProgress
                    : null
                }
                onDownload={() => download(version.version)}
                onUpdate={() => update(version.version)}
                onRemove={() => remove(version.version)}
                onSetDefault={() => setDefault(version.version)}
              />
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function VersionRow({
  version,
  isOperating,
  downloadProgress,
  onDownload,
  onUpdate,
  onRemove,
  onSetDefault,
}: {
  version: PhpVersion;
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  onDownload: () => void;
  onUpdate: () => void;
  onRemove: () => void;
  onSetDefault: () => void;
}) {
  const { t } = useTranslation();
  const canRemove = version.is_installed && !version.is_default;
  const canSetDefault = version.is_installed && !version.is_default;

  return (
    <div className="flex items-center justify-between rounded-lg border p-4 h-14">
      {/* Left side: version + badges */}
      <div className="flex items-center gap-3">
        <span
          className={cn(
            "font-mono font-medium",
            !version.is_installed && "text-muted-foreground"
          )}
        >
          PHP {version.version}
        </span>
        {version.update_available && (
          <span className="text-xs italic text-muted-foreground">
            ({version.installed_patch} → {version.latest_patch})
          </span>
        )}
        {version.is_default && <Badge>{t("Default")}</Badge>}
      </div>

      {/* Right side: progress or actions */}
      <div className="flex items-center gap-2">
        {downloadProgress ? (
          <div className="w-32 h-1.5 bg-muted rounded-full overflow-hidden">
            <div
              className="h-full bg-primary rounded-full transition-all duration-150 ease-out"
              style={{ width: `${downloadProgress.percentage}%` }}
            />
          </div>
        ) : version.is_installed ? (
          <>
            {version.update_available && (
              <GlassIconButton
                onClick={onUpdate}
                disabled={isOperating}
                title={t("Update")}
              >
                <ArrowDownCircle className="size-4 text-warning" />
              </GlassIconButton>
            )}
            {canSetDefault && (
              <GlassIconButton
                onClick={onSetDefault}
                disabled={isOperating}
                title={t("Set as default")}
              >
                <Star className="size-4" />
              </GlassIconButton>
            )}
            {canRemove && (
              <GlassIconButton
                onClick={onRemove}
                disabled={isOperating}
                title={t("Remove")}
              >
                <Trash2 className="size-4" />
              </GlassIconButton>
            )}
          </>
        ) : (
          <GlassIconButton
            onClick={onDownload}
            disabled={isOperating}
            title={t("Install")}
          >
            <Download className="size-4" />
          </GlassIconButton>
        )}
      </div>
    </div>
  );
}
