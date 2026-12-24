import { createFileRoute } from "@tanstack/react-router";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { RefreshCw, Settings } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { PhpConfigDialog } from "@/components/php-config-dialog";
import { ShellWarningsCard } from "@/components/shell-warnings-card";
import { ToolVersionRow } from "@/components/tool-version-row";
import { phpQueries, composerQueries } from "@/lib/queries/php";
import { usePhpRuntime } from "@/hooks/queries/use-php";
import { canRemoveVersion, getVersionUpdateInfo } from "@/lib/service-status";
import { getErrorMessage, cn } from "@/lib/utils";
import type { PhpConfig } from "@/types";

export const Route = createFileRoute("/php")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.query({ ...phpQueries.versions(), staleTime: "static" }),
      queryClient.query({ ...composerQueries.info(), staleTime: "static" }),
    ]),
  component: PhpPage,
});

function PhpPage() {
  const { t } = useTranslation();
  const {
    versions,
    companionInfo: composerInfo,
    isRefreshing,
    isOperating,
    downloadProgress,
    installPhase,
    companionDownloadProgress: composerDownloadProgress,
    companionInstallPhase: composerInstallPhase,
    error,
    refresh,
    download,
    update,
    remove,
    setDefault,
    installOrUpdateCompanion: updateComposer,
  } = usePhpRuntime();

  const [versionToRemove, setVersionToRemove] = useState<string | null>(null);
  const [configDialog, setConfigDialog] = useState<{
    version: string;
    config: PhpConfig;
  } | null>(null);

  const [configError, setConfigError] = useState<string | null>(null);
  const queryClient = useQueryClient();
  const handleOpenConfig = async (version: string) => {
    setConfigError(null);
    try {
      const config = await queryClient.query(phpQueries.config(version));
      setConfigDialog({ version, config });
    } catch (reason) {
      setConfigError(getErrorMessage(reason, t("Something went wrong")));
    }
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
      <div className="flex-1 overflow-y-auto p-4">
        <ErrorBanner error={configError ?? error} className="mb-4" />

        <div className="space-y-6">
          <ShellWarningsCard />

          {/* Composer Section */}
          {composerInfo && (
            <div className="space-y-2">
              <h2 className="text-sm font-medium text-muted-foreground px-1">Composer</h2>
              <ToolVersionRow
                label={composerInfo.version}
                isInstalled={true}
                isDefault={false}
                updateAvailable={composerInfo.update_available}
                updateInfo={
                  composerInfo.update_available && composerInfo.latest_version
                    ? `${composerInfo.version} → ${composerInfo.latest_version}`
                    : undefined
                }
                downloadProgress={composerDownloadProgress}
                installPhase={composerInstallPhase}
                isOperating={isOperating}
                onDownload={() => {}}
                onUpdate={updateComposer}
              />
            </div>
          )}

          {/* PHP Section */}
          <div className="space-y-2">
            <h2 className="text-sm font-medium text-muted-foreground px-1">PHP</h2>
            {!versions.length && !error && (
              <p role="status" className="px-1 text-sm text-muted-foreground">
                {isRefreshing ? t("Loading...") : t("No PHP versions available.")}
              </p>
            )}
            {versions.map((version) => (
              <ToolVersionRow
                key={version.version}
                label={version.version}
                isInstalled={version.is_installed}
                isDefault={version.is_default}
                updateAvailable={version.update_available}
                updateInfo={
                  version.update_available
                    ? getVersionUpdateInfo(t, version.installed_patch, version.latest_patch)
                    : undefined
                }
                downloadProgress={
                  downloadProgress?.version === version.version ? downloadProgress : null
                }
                installPhase={downloadProgress?.version === version.version ? installPhase : null}
                isOperating={isOperating}
                onDownload={() => download(version.version)}
                onUpdate={() => update(version.version)}
                onRemove={
                  canRemoveVersion(versions, version.version)
                    ? () => setVersionToRemove(version.version)
                    : undefined
                }
                onSetDefault={() => setDefault(version.version)}
                extraActions={
                  version.is_installed ? (
                    <GlassIconButton
                      onClick={() => handleOpenConfig(version.version)}
                      disabled={isOperating}
                      title={t("Settings")}
                    >
                      <Settings className="size-4" />
                    </GlassIconButton>
                  ) : undefined
                }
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
