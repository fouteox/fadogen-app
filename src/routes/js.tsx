import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { ToolVersionRow } from "@/components/tool-version-row";
import { nodeQueries, bunQueries } from "@/lib/queries/node";
import { useNodeRuntime } from "@/hooks/queries/use-node";
import { cn } from "@/lib/utils";

export const Route = createFileRoute("/js")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(nodeQueries.versions()),
      queryClient.ensureQueryData(bunQueries.info()),
    ]),
  component: JsPage,
});

function JsPage() {
  const { t } = useTranslation();
  const {
    versions,
    companionInfo: bunInfo,
    isRefreshing,
    isOperating,
    downloadProgress,
    installPhase,
    companionDownloadProgress: bunDownloadProgress,
    companionInstallPhase: bunInstallPhase,
    error,
    refresh,
    download,
    update,
    remove,
    setDefault,
    installOrUpdateCompanion: installBun,
    removeCompanion: removeBun,
  } = useNodeRuntime();

  const [versionToRemove, setVersionToRemove] = useState<string | null>(null);
  const [showBunRemoveDialog, setShowBunRemoveDialog] = useState(false);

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
        <ErrorBanner error={error} className="mb-4" />

        <div className="space-y-6">
          {/* Bun Section */}
          <div className="space-y-2">
            <h2 className="text-sm font-medium text-muted-foreground px-1">Bun</h2>
            {bunInfo && (
              <ToolVersionRow
                label={bunInfo.is_installed ? bunInfo.version : t("Not installed")}
                isInstalled={bunInfo.is_installed}
                isDefault={false}
                updateAvailable={bunInfo.update_available}
                updateInfo={
                  bunInfo.update_available && bunInfo.latest_version
                    ? `${bunInfo.version} → ${bunInfo.latest_version}`
                    : undefined
                }
                downloadProgress={bunDownloadProgress}
                installPhase={bunInstallPhase}
                isOperating={isOperating}
                onDownload={installBun}
                onUpdate={installBun}
                onRemove={() => setShowBunRemoveDialog(true)}
              />
            )}
          </div>

          {/* Node.js Section */}
          <div className="space-y-2">
            <h2 className="text-sm font-medium text-muted-foreground px-1">Node.js</h2>
            {versions.map((version) => (
              <ToolVersionRow
                key={version.major}
                label={version.major}
                isInstalled={version.is_installed}
                isDefault={version.is_default}
                updateAvailable={version.update_available}
                updateInfo={
                  version.update_available
                    ? `${version.installed_patch} → ${version.latest_patch}`
                    : undefined
                }
                badges={[
                  ...(version.is_lts ? [{ label: "LTS", variant: "secondary" as const }] : []),
                  ...(version.is_eol ? [{ label: "EOL", variant: "destructive" as const }] : []),
                ]}
                downloadProgress={
                  downloadProgress?.version === version.major ? downloadProgress : null
                }
                installPhase={downloadProgress?.version === version.major ? installPhase : null}
                isOperating={isOperating}
                onDownload={() => download(version.major)}
                onUpdate={() => update(version.major)}
                onRemove={() => setVersionToRemove(version.major)}
                onSetDefault={() => setDefault(version.major)}
              />
            ))}
          </div>
        </div>
      </div>

      <ConfirmDeleteDialog
        open={versionToRemove !== null}
        onOpenChange={(open) => !open && setVersionToRemove(null)}
        title={t("Remove Node.js version")}
        description={t(
          "Are you sure you want to remove this Node.js version? This action cannot be undone.",
        )}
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
          removeBun?.();
          setShowBunRemoveDialog(false);
        }}
      />
    </div>
  );
}
