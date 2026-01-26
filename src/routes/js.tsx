import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useCallback, useEffect, useState } from "react";
import { Download, Trash2, Star, AlertTriangle, RefreshCw, ArrowDownCircle } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import { useNodeStore } from "@/stores/node";
import { useTauriEvent } from "@/hooks/use-tauri-events";
import { cn } from "@/lib/utils";
import type { NodeVersion, DownloadProgress, BunInfo, BunDownloadProgress } from "@/types";

export const Route = createFileRoute("/js")({
  component: JsPage,
});

function JsPage() {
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
    // Bun
    bunInfo,
    bunDownloadProgress,
    installBun,
    removeBun,
    setBunDownloadProgress,
    completeBunDownload,
  } = useNodeStore();

  const [versionToRemove, setVersionToRemove] = useState<string | null>(null);
  const [showBunRemoveDialog, setShowBunRemoveDialog] = useState(false);

  useEffect(() => {
    initialize();
  }, [initialize]);

  // Node.js events
  const handleProgress = useCallback(
    (progress: DownloadProgress) => {
      setDownloadProgress(progress);
    },
    [setDownloadProgress]
  );
  useTauriEvent<DownloadProgress>("node-download-progress", handleProgress);

  const handleComplete = useCallback(() => {
    completeDownload();
  }, [completeDownload]);
  useTauriEvent<string>("node-download-complete", handleComplete);

  // Bun events
  const handleBunProgress = useCallback(
    (progress: BunDownloadProgress) => {
      setBunDownloadProgress(progress);
    },
    [setBunDownloadProgress]
  );
  useTauriEvent<BunDownloadProgress>("bun-download-progress", handleBunProgress);

  const handleBunComplete = useCallback(() => {
    completeBunDownload();
  }, [completeBunDownload]);
  useTauriEvent<string>("bun-download-complete", handleBunComplete);

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Node.js & Bun")}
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
      <div className="flex-1 overflow-y-auto px-2">
        {error && (
          <div className="mb-4 flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{error}</span>
          </div>
        )}

        {isLoading ? (
          <div className="space-y-6">
            <div className="space-y-2">
              <Skeleton className="h-4 w-12 mx-1" />
              <Skeleton className="h-14 w-full rounded-lg" />
            </div>
            <div className="space-y-2">
              <Skeleton className="h-4 w-20 mx-1" />
              <Skeleton className="h-14 w-full rounded-lg" />
              <Skeleton className="h-14 w-full rounded-lg" />
              <Skeleton className="h-14 w-full rounded-lg" />
            </div>
          </div>
        ) : (
          <div className="space-y-6">
            {/* Bun Section */}
            <div className="space-y-2">
              <h2 className="text-sm font-medium text-muted-foreground px-1">
                Bun
              </h2>
              <BunRow
                info={bunInfo}
                isOperating={isOperating}
                downloadProgress={bunDownloadProgress}
                onInstall={installBun}
                onRemove={() => setShowBunRemoveDialog(true)}
              />
            </div>

            {/* Node.js Section */}
            <div className="space-y-2">
              <h2 className="text-sm font-medium text-muted-foreground px-1">
                Node.js
              </h2>
              {versions.map((version) => (
                <NodeVersionRow
                  key={version.major}
                  version={version}
                  isOperating={isOperating}
                  downloadProgress={
                    downloadProgress?.version === version.major
                      ? downloadProgress
                      : null
                  }
                  onDownload={() => download(version.major)}
                  onUpdate={() => update(version.major)}
                  onRemove={() => setVersionToRemove(version.major)}
                  onSetDefault={() => setDefault(version.major)}
                />
              ))}
            </div>
          </div>
        )}
      </div>

      <ConfirmDeleteDialog
        open={versionToRemove !== null}
        onOpenChange={(open) => !open && setVersionToRemove(null)}
        title={t("Remove Node.js version")}
        description={t("Are you sure you want to remove this Node.js version? This action cannot be undone.")}
        itemLabel={versionToRemove ? `Node.js ${versionToRemove}` : undefined}
        onConfirm={() => {
          if (versionToRemove) {
            remove(versionToRemove);
            setVersionToRemove(null);
          }
        }}
      />

      <ConfirmDeleteDialog
        open={showBunRemoveDialog}
        onOpenChange={setShowBunRemoveDialog}
        title={t("Remove Bun")}
        description={t("Are you sure you want to remove Bun? This action cannot be undone.")}
        itemLabel="Bun"
        onConfirm={() => {
          removeBun();
          setShowBunRemoveDialog(false);
        }}
      />
    </div>
  );
}

function NodeVersionRow({
  version,
  isOperating,
  downloadProgress,
  onDownload,
  onUpdate,
  onRemove,
  onSetDefault,
}: {
  version: NodeVersion;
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
      <div className="flex items-center gap-3">
        <span
          className={cn(
            "font-mono font-medium",
            !version.is_installed && "text-muted-foreground"
          )}
        >
          {version.major}
        </span>
        {version.update_available && (
          <span className="text-xs italic text-muted-foreground">
            ({version.installed_patch} → {version.latest_patch})
          </span>
        )}
        {version.is_default && <Badge>{t("Default")}</Badge>}
        {version.is_lts && <Badge variant="secondary">LTS</Badge>}
        {version.is_eol && <Badge variant="destructive">EOL</Badge>}
      </div>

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

function BunRow({
  info,
  isOperating,
  downloadProgress,
  onInstall,
  onRemove,
}: {
  info: BunInfo | null;
  isOperating: boolean;
  downloadProgress: BunDownloadProgress | null;
  onInstall: () => void;
  onRemove: () => void;
}) {
  const { t } = useTranslation();

  if (!info) {
    return <Skeleton className="h-14 w-full rounded-lg" />;
  }

  return (
    <div className="flex items-center justify-between rounded-lg border p-4 h-14">
      <div className="flex items-center gap-3">
        <span
          className={cn(
            "font-mono font-medium",
            !info.is_installed && "text-muted-foreground"
          )}
        >
          {info.is_installed ? info.version : t("Not installed")}
        </span>
        {info.update_available && info.latest_version && (
          <span className="text-xs italic text-muted-foreground">
            ({info.version} → {info.latest_version})
          </span>
        )}
      </div>

      <div className="flex items-center gap-2">
        {downloadProgress ? (
          <div className="w-32 h-1.5 bg-muted rounded-full overflow-hidden">
            <div
              className="h-full bg-primary rounded-full transition-all duration-150 ease-out"
              style={{ width: `${downloadProgress.percentage}%` }}
            />
          </div>
        ) : info.is_installed ? (
          <>
            {info.update_available && (
              <GlassIconButton
                onClick={onInstall}
                disabled={isOperating}
                title={t("Update")}
              >
                <ArrowDownCircle className="size-4 text-warning" />
              </GlassIconButton>
            )}
            <GlassIconButton
              onClick={onRemove}
              disabled={isOperating}
              title={t("Remove")}
            >
              <Trash2 className="size-4" />
            </GlassIconButton>
          </>
        ) : (
          <GlassIconButton
            onClick={onInstall}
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
