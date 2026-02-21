import { createFileRoute } from "@tanstack/react-router";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import {
  Download,
  Trash2,
  Star,
  AlertTriangle,
  RefreshCw,
  ArrowDownCircle,
  Settings,
} from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { PhpConfigDialog } from "@/components/php-config-dialog";
import { Badge } from "@/components/ui/badge";
import { Progress } from "@/components/ui/progress";
import { phpQueries, composerQueries } from "@/lib/queries/php";
import { usePhpRuntime } from "@/hooks/queries/use-php";
import { cn } from "@/lib/utils";
import type {
  PhpVersion,
  PhpConfig,
  DownloadProgress,
  ComposerInfo,
  ComposerDownloadProgress,
} from "@/types";

export const Route = createFileRoute("/php")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(phpQueries.versions()),
      queryClient.ensureQueryData(composerQueries.info()),
    ]),
  component: PhpPage,
});

function PhpPage() {
  const { t } = useTranslation();
  const {
    versions,
    composerInfo,
    isRefreshing,
    isOperating,
    downloadProgress,
    composerDownloadProgress,
    error,
    refresh,
    download,
    update,
    remove,
    setDefault,
    updateComposer,
  } = usePhpRuntime();

  const [versionToRemove, setVersionToRemove] = useState<string | null>(null);
  const [configDialog, setConfigDialog] = useState<{
    version: string;
    config: PhpConfig;
  } | null>(null);

  const queryClient = useQueryClient();
  const handleOpenConfig = async (version: string) => {
    const config = await queryClient.fetchQuery(phpQueries.config(version));
    setConfigDialog({ version, config });
  };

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
      <div className="flex-1 overflow-y-auto px-2">
        {error && (
          <div className="mb-4 flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{error}</span>
          </div>
        )}

        <div className="space-y-6">
          {/* Composer Section */}
          {composerInfo && (
            <div className="space-y-2">
              <h2 className="text-sm font-medium text-muted-foreground px-1">Composer</h2>
              <ComposerRow
                info={composerInfo}
                isOperating={isOperating}
                downloadProgress={composerDownloadProgress}
                onUpdate={updateComposer}
              />
            </div>
          )}

          {/* PHP Section */}
          <div className="space-y-2">
            <h2 className="text-sm font-medium text-muted-foreground px-1">PHP</h2>
            {versions.map((version) => (
              <VersionRow
                key={version.version}
                version={version}
                isOperating={isOperating}
                downloadProgress={
                  downloadProgress?.version === version.version ? downloadProgress : null
                }
                onDownload={() => download(version.version)}
                onUpdate={() => update(version.version)}
                onRemove={() => setVersionToRemove(version.version)}
                onSetDefault={() => setDefault(version.version)}
                onOpenConfig={() => handleOpenConfig(version.version)}
              />
            ))}
          </div>
        </div>
      </div>

      <ConfirmDeleteDialog
        open={versionToRemove !== null}
        onOpenChange={(open) => !open && setVersionToRemove(null)}
        title={t("Remove PHP version")}
        description={t(
          "Are you sure you want to remove this PHP version? This action cannot be undone.",
        )}
        itemLabel={versionToRemove ? `PHP ${versionToRemove}` : undefined}
        onConfirm={() => {
          if (versionToRemove) {
            remove(versionToRemove);
            setVersionToRemove(null);
          }
        }}
      />

      {configDialog && (
        <PhpConfigDialog
          open={true}
          onOpenChange={(open) => !open && setConfigDialog(null)}
          version={configDialog.version}
          initialConfig={configDialog.config}
        />
      )}
    </div>
  );
}

function ComposerRow({
  info,
  isOperating,
  downloadProgress,
  onUpdate,
}: {
  info: ComposerInfo;
  isOperating: boolean;
  downloadProgress: ComposerDownloadProgress | null;
  onUpdate: () => void;
}) {
  const { t } = useTranslation();

  return (
    <div className="flex items-center justify-between rounded-lg border p-4 h-14">
      <div className="flex items-center gap-3">
        <span className="font-mono font-medium">{info.version}</span>
        {info.update_available && info.latest_version && (
          <span className="text-xs italic text-muted-foreground">
            ({info.version} → {info.latest_version})
          </span>
        )}
      </div>
      <div className="flex items-center gap-2">
        {downloadProgress ? (
          <Progress value={downloadProgress.percentage} className="w-32" />
        ) : info.update_available ? (
          <GlassIconButton onClick={onUpdate} disabled={isOperating} title={t("Update")}>
            <ArrowDownCircle className="size-4 text-warning" />
          </GlassIconButton>
        ) : null}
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
  onOpenConfig,
}: {
  version: PhpVersion;
  isOperating: boolean;
  downloadProgress: DownloadProgress | null;
  onDownload: () => void;
  onUpdate: () => void;
  onRemove: () => void;
  onSetDefault: () => void;
  onOpenConfig: () => void;
}) {
  const { t } = useTranslation();
  const canRemove = version.is_installed && !version.is_default;
  const canSetDefault = version.is_installed && !version.is_default;

  return (
    <div className="flex items-center justify-between rounded-lg border p-4 h-14">
      {/* Left side: version + badges */}
      <div className="flex items-center gap-3">
        <span
          className={cn("font-mono font-medium", !version.is_installed && "text-muted-foreground")}
        >
          {version.version}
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
          <Progress value={downloadProgress.percentage} className="w-32" />
        ) : version.is_installed ? (
          <>
            {version.update_available && (
              <GlassIconButton onClick={onUpdate} disabled={isOperating} title={t("Update")}>
                <ArrowDownCircle className="size-4 text-warning" />
              </GlassIconButton>
            )}
            <GlassIconButton onClick={onOpenConfig} disabled={isOperating} title={t("Settings")}>
              <Settings className="size-4" />
            </GlassIconButton>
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
