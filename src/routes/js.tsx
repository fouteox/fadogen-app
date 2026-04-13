import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { ToolVersionRow } from "@/components/tool-version-row";
import { vpQueries, bunQueries } from "@/lib/queries/vp";
import { useJsRuntime } from "@/hooks/queries/use-vp";
import { cn } from "@/lib/utils";

export const Route = createFileRoute("/js")({
  loader: ({ context: { queryClient } }) =>
    Promise.all([
      queryClient.ensureQueryData(vpQueries.status()),
      queryClient.ensureQueryData(vpQueries.versions()),
      queryClient.ensureQueryData(vpQueries.remoteVersions()),
      queryClient.ensureQueryData(bunQueries.info()),
    ]),
  component: JsPage,
});

function JsPage() {
  const { t } = useTranslation();
  const rt = useJsRuntime();

  const [versionToRemove, setVersionToRemove] = useState<string | null>(null);
  const [showBunRemoveDialog, setShowBunRemoveDialog] = useState(false);
  const [showVpRemoveDialog, setShowVpRemoveDialog] = useState(false);

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("JavaScript")}
        actions={
          <GlassIconButton
            onClick={rt.refresh}
            disabled={rt.isRefreshing || rt.isOperating}
            title={t("Refresh")}
          >
            <RefreshCw className={cn("size-4", rt.isRefreshing && "animate-spin")} />
          </GlassIconButton>
        }
      />
      <div className="flex-1 overflow-y-auto px-2">
        <ErrorBanner error={rt.error} className="mb-4" />

        <div className="space-y-6">
          {/* Bun — standalone */}
          <div className="space-y-2">
            <h2 className="text-sm font-medium text-muted-foreground px-1">Bun</h2>
            {rt.bunInfo && (
              <ToolVersionRow
                label={rt.bunInfo.is_installed ? rt.bunInfo.version : t("Not installed")}
                isInstalled={rt.bunInfo.is_installed}
                isDefault={false}
                updateAvailable={rt.bunInfo.update_available}
                updateInfo={
                  rt.bunInfo.update_available && rt.bunInfo.latest_version
                    ? `${rt.bunInfo.version} → ${rt.bunInfo.latest_version}`
                    : undefined
                }
                downloadProgress={rt.bunDownloadProgress}
                installPhase={rt.bunInstallPhase}
                isOperating={rt.isOperating}
                onDownload={rt.installBun}
                onUpdate={rt.installBun}
                onRemove={() => setShowBunRemoveDialog(true)}
              />
            )}
          </div>

          {/* Vite+ — with Node.js integrated as a single group */}
          <div className="space-y-2">
            <h2 className="text-sm font-medium text-muted-foreground px-1">Vite+</h2>
            <div className="overflow-hidden rounded-lg border [&>*+*]:border-t">
              <div className="[&>div]:rounded-none [&>div]:border-0">
                <ToolVersionRow
                  label={rt.vpMissing ? t("Not installed") : (rt.vpVersion ?? "")}
                  isInstalled={!rt.vpMissing}
                  isDefault={false}
                  updateAvailable={rt.vpUpdateAvailable}
                  updateInfo={
                    rt.vpUpdateAvailable && rt.vpLatestVersion
                      ? `${rt.vpVersion} → ${rt.vpLatestVersion}`
                      : undefined
                  }
                  downloadProgress={null}
                  installPhase={rt.vpInstallPending || rt.vpUpgradePending ? "extracting" : null}
                  isOperating={rt.isOperating}
                  onDownload={rt.installVp}
                  onUpdate={rt.upgradeVp}
                  onRemove={!rt.vpMissing ? () => setShowVpRemoveDialog(true) : undefined}
                />
              </div>
              {!rt.vpMissing && (
                <>
                  <div className="bg-muted/30 px-4 py-1.5">
                    <span className="text-xs font-medium text-muted-foreground">Node.js</span>
                  </div>
                  {rt.versions.map((version) => (
                    <div key={version.version} className="[&>div]:rounded-none [&>div]:border-0">
                      <ToolVersionRow
                        label={version.version}
                        isInstalled={version.isInstalled}
                        isDefault={version.isDefault}
                        updateAvailable={false}
                        badges={
                          version.lts ? [{ label: "LTS", variant: "secondary" as const }] : []
                        }
                        downloadProgress={null}
                        installPhase={null}
                        isOperating={rt.isOperating}
                        onDownload={() => rt.installNode(version.version)}
                        onUpdate={() => rt.installNode(version.version)}
                        onRemove={
                          version.isInstalled
                            ? () => setVersionToRemove(version.version)
                            : undefined
                        }
                        onSetDefault={
                          version.isInstalled ? () => rt.setDefaultNode(version.version) : undefined
                        }
                      />
                    </div>
                  ))}
                </>
              )}
            </div>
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
            rt.uninstallNode(versionToRemove);
            setVersionToRemove(null);
          }
        }}
      />

      <ConfirmDeleteDialog
        open={showVpRemoveDialog}
        onOpenChange={setShowVpRemoveDialog}
        title={t("Remove Vite+")}
        description={t(
          "This will remove Vite+ and all managed Node.js versions. This action cannot be undone.",
        )}
        itemLabel="Vite+"
        onConfirm={() => {
          rt.removeVp();
          setShowVpRemoveDialog(false);
        }}
      />

      <ConfirmDeleteDialog
        open={showBunRemoveDialog}
        onOpenChange={setShowBunRemoveDialog}
        title={t("Remove Bun")}
        description={t("Are you sure you want to remove Bun? This action cannot be undone.")}
        itemLabel="Bun"
        onConfirm={() => {
          rt.removeBun();
          setShowBunRemoveDialog(false);
        }}
      />
    </div>
  );
}
