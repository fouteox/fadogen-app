import { ComponentTabs } from "@/components/component-tabs";
import { noop } from "@tanstack/react-query";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { RefreshCw } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { ToolVersionRow } from "@/components/tool-version-row";
import { Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@/components/ui/empty";
import { vpQueries } from "@/lib/queries/vp";
import { useJsRuntime, type VpVersionAction, type VpVersionTarget } from "@/hooks/queries/use-vp";
import { VP_COMPONENT_LABELS, type VpPageComponent } from "@/lib/vp-catalog";
import { cn } from "@/lib/utils";

export const Route = createFileRoute("/js")({
  loader: ({ context: { queryClient } }) => {
    // Network-bound: kicked off but not awaited, so neither the update badge
    // nor the registry catalog ever blocks navigation. Installed versions
    // render first; installable ones fill in when the registry answers.
    void queryClient.query(vpQueries.updateCheck()).catch(noop);
    void queryClient.query({ ...vpQueries.envListRemote(), staleTime: "static" }).catch(noop);
    // Local and fast: awaited so the page renders complete.
    return Promise.all([
      queryClient.query({ ...vpQueries.status(), staleTime: "static" }),
      queryClient.query({ ...vpQueries.envList(), staleTime: "static" }),
    ]);
  },
  component: JsPage,
});

function JsPage() {
  const { t } = useTranslation();
  const rt = useJsRuntime();

  const [component, setComponent] = useState<VpPageComponent>("node");
  const [versionToRemove, setVersionToRemove] = useState<VpVersionTarget | null>(null);
  const [showVpRemoveDialog, setShowVpRemoveDialog] = useState(false);

  const busyLabels: Record<VpVersionAction, string> = {
    install: t("Installing..."),
    update: t("Updating..."),
    uninstall: t("Removing..."),
    setDefault: t("Applying..."),
    unsetDefault: t("Applying..."),
  };
  const vpBusyLabel = rt.vpInstallPending
    ? t("Installing...")
    : rt.vpUpgradePending
      ? t("Updating...")
      : rt.vpRemovePending
        ? t("Removing...")
        : null;

  const rows = rt.catalog[component];
  const label = VP_COMPONENT_LABELS[component];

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
      <div className="flex-1 overflow-y-auto p-4">
        <ErrorBanner error={rt.error} className="mb-4" />

        <div className="space-y-6">
          <section className="space-y-2">
            <h2 className="px-1 text-sm font-medium text-muted-foreground">Vite+</h2>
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
              busyLabel={vpBusyLabel}
              isOperating={rt.isOperating}
              onDownload={rt.installVp}
              onUpdate={rt.upgradeVp}
              onRemove={rt.vpMissing ? undefined : () => setShowVpRemoveDialog(true)}
            />
          </section>

          {rt.vpMissing ? (
            <Empty className="border">
              <EmptyHeader>
                <EmptyTitle>{t("Vite+ not installed")}</EmptyTitle>
                <EmptyDescription>
                  {t("Install Vite+ to manage Node.js and package managers.")}
                </EmptyDescription>
              </EmptyHeader>
            </Empty>
          ) : (
            <section className="space-y-2">
              <ComponentTabs catalog={rt.catalog} selected={component} onSelect={setComponent} />
              <div
                role="tabpanel"
                id="vp-panel"
                tabIndex={0}
                aria-labelledby={`vp-tab-${component}`}
                className="overflow-hidden rounded-lg border [&>*+*]:border-t [&>div]:rounded-none [&>div]:border-0"
              >
                {rt.remoteFailed && (
                  <p role="alert" className="p-3 text-sm text-destructive">
                    {t("Could not load the version catalog.")}
                  </p>
                )}
                {!rows.length && !rt.remoteFailed && (
                  <p role="status" className="p-3 text-sm text-muted-foreground">
                    {rt.remoteLoading ? t("Loading...") : t("No versions available.")}
                  </p>
                )}
                {rows.map((row) => {
                  const target = { component, version: row.version };
                  const isPendingRow =
                    rt.pending?.target.component === component &&
                    rt.pending.target.version === row.version;
                  return (
                    <ToolVersionRow
                      key={row.version}
                      label={row.version}
                      isInstalled={row.isInstalled}
                      isDefault={row.isDefault}
                      updateAvailable={row.updateTo !== null}
                      updateInfo={row.updateTo ? `${row.version} → ${row.updateTo}` : undefined}
                      badges={row.lts ? [{ label: `LTS ${row.lts}`, variant: "secondary" }] : []}
                      downloadProgress={null}
                      busyLabel={isPendingRow && rt.pending ? busyLabels[rt.pending.action] : null}
                      isOperating={rt.isOperating}
                      onDownload={() => rt.install(target)}
                      onUpdate={() => row.updateTo && rt.update({ ...target, to: row.updateTo })}
                      onRemove={() => setVersionToRemove(target)}
                      onSetDefault={() => rt.setDefault(target)}
                      onUnsetDefault={() => rt.unsetDefault(component)}
                    />
                  );
                })}
              </div>
            </section>
          )}
        </div>
      </div>

      <ConfirmDeleteDialog
        open={versionToRemove !== null}
        onOpenChange={(open) => !open && setVersionToRemove(null)}
        title={t("Remove {{component}} version", {
          component: versionToRemove ? VP_COMPONENT_LABELS[versionToRemove.component] : label,
        })}
        description={t(
          "Are you sure you want to remove this version? This action cannot be undone.",
        )}
        itemLabel={
          versionToRemove
            ? `${VP_COMPONENT_LABELS[versionToRemove.component]} ${versionToRemove.version}`
            : undefined
        }
        onConfirm={() => {
          if (versionToRemove) {
            rt.uninstall(versionToRemove);
            setVersionToRemove(null);
          }
        }}
      />

      <ConfirmDeleteDialog
        open={showVpRemoveDialog}
        onOpenChange={setShowVpRemoveDialog}
        title={t("Remove Vite+")}
        description={t(
          "This will remove Vite+ and every managed Node.js and package-manager version. This action cannot be undone.",
        )}
        itemLabel="Vite+"
        onConfirm={() => {
          rt.removeVp();
          setShowVpRemoveDialog(false);
        }}
      />
    </div>
  );
}
