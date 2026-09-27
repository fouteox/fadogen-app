import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useQuery } from "@tanstack/react-query";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { LogsViewer } from "@/components/logs-viewer";
import { EnvVariablesDialog, type EnvSource } from "@/components/env-variables-dialog";
import { SingletonServiceSettingsDialog } from "@/components/singleton-service-settings-dialog";
import { Badge } from "@/components/ui/badge";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import {
  ArrowDownCircle,
  Download,
  FileCode,
  Info,
  Pencil,
  Play,
  RefreshCw,
  Square,
  Trash2,
} from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { InstallProgress } from "@/components/install-progress";
import type { LucideIcon } from "lucide-react";
import {
  useSingletonService,
  type SingletonServiceConfig,
} from "@/hooks/queries/use-singleton-service";
import { useQueryLiveLogs } from "@/hooks/use-query-live-logs";
import type { singletonServiceQueries } from "@/lib/queries/singleton-service";
import { modeQueries } from "@/lib/queries/mode";
import { nativeServiceHost, type SharedNativeBuild } from "@/lib/native-builds";

interface BaseSingletonStatus {
  status: string;
  config: { version: string; autoStart: boolean } | null;
  latestVersion: string | null;
  updateAvailable: boolean;
}

export interface SingletonServicePageConfig<
  TStatus extends BaseSingletonStatus,
> extends SingletonServiceConfig<TStatus> {
  serviceName: string;
  icon: LucideIcon;

  logsQueryKey: readonly string[];
  getLogs: () => Promise<string[]>;
  clearLogs: () => Promise<void>;
  logEventChannel: string;

  defaultPort: number;
  portLabel: string;
  portHint?: string;

  /** The build whose presence on this platform decides whether the service
   *  runs natively or in the pods; a service without one is always native. */
  nativeBuild?: SharedNativeBuild;

  getPort: (status: TStatus) => number | null;

  emptyTitle: string;
  emptyDescription: string;
  learnMoreUrl: string;

  removeDescription: string;

  env: EnvSource<ReturnType<typeof singletonServiceQueries.credentials>>;
  /** What the dialog of the block adds under its description. */
  envNote?: string;

  /** Gestures of this service alone, offered only while it runs and no
   *  operation is under way: a stop, an update or a reconfiguration leaves
   *  the status at running until it ends. */
  runningActions?: ReactNode;
}

export function SingletonServicePage<TStatus extends BaseSingletonStatus>({
  config,
}: {
  config: SingletonServicePageConfig<TStatus>;
}) {
  const { t } = useTranslation();
  const service = useSingletonService(config);
  const { nativeBuild } = config;
  const builds = useQuery({ ...modeQueries.nativeBuilds(), enabled: nativeBuild !== undefined });
  // A read that failed is an open question, even over the facts an earlier
  // read left in the cache.
  const host =
    nativeBuild === undefined
      ? "native"
      : nativeServiceHost(builds.isError ? undefined : builds.data, nativeBuild);
  const isNative = host === "native";
  const isInstalled = service.status?.status !== "not_installed";
  const { logs, clearLogs } = useQueryLiveLogs({
    queryKey: config.logsQueryKey,
    queryFn: config.getLogs,
    eventChannel: config.logEventChannel,
    clearFn: config.clearLogs,
    enabled: isInstalled && isNative,
  });

  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const [settingsDialogMode, setSettingsDialogMode] = useState<"install" | "config" | null>(null);
  const [showEnvDialog, setShowEnvDialog] = useState(false);

  // Fresh facts that no longer say native close whatever a gesture opened:
  // its submit would reach a service this platform does not run natively.
  const [wasNative, setWasNative] = useState(isNative);
  if (wasNative !== isNative) {
    setWasNative(isNative);
    if (!isNative) {
      setShowRemoveDialog(false);
      setSettingsDialogMode(null);
      setShowEnvDialog(false);
    }
  }

  const isRunning = service.status?.status === "running";

  const handleInstall = (port: number, autoStart: boolean) => {
    setSettingsDialogMode(null);
    service.install(port, autoStart);
  };

  const handleUpdateConfig = (port: number, autoStart: boolean) => {
    service.updateConfig(port, autoStart, {
      onSuccess: () => setSettingsDialogMode(null),
    });
  };

  const handleRemove = () => {
    service.remove({ onSettled: () => setShowRemoveDialog(false) });
  };

  const currentPort = service.status ? config.getPort(service.status as TStatus) : null;

  const toolbarActions = isInstalled ? (
    <div className="flex items-center gap-1">
      <GlassIconButton
        onClick={() => service.checkUpdate()}
        disabled={service.isOperating}
        title={t("Check for updates")}
      >
        <RefreshCw className="size-4" />
      </GlassIconButton>
      {service.status?.updateAvailable && (
        <GlassIconButton
          onClick={() => service.update()}
          disabled={service.isOperating}
          title={t("Update")}
        >
          <ArrowDownCircle className="size-4 text-warning" />
        </GlassIconButton>
      )}
      <GlassIconButton
        onClick={() => setShowRemoveDialog(true)}
        disabled={service.isOperating || isRunning}
        title={t("Remove")}
      >
        <Trash2 className="size-4" />
      </GlassIconButton>
      {isRunning && !service.isOperating && config.runningActions}
      <GlassIconButton onClick={() => setShowEnvDialog(true)} title={t("Environment Variables")}>
        <FileCode className="size-4" />
      </GlassIconButton>
      <GlassIconButton
        onClick={() => setSettingsDialogMode("config")}
        disabled={service.isOperating}
        title={t("Configuration")}
      >
        <Pencil className="size-4" />
      </GlassIconButton>
      {isRunning ? (
        <GlassIconButton
          onClick={() => service.stop()}
          disabled={service.isOperating}
          title={t("Stop")}
        >
          <Square className="size-4" />
        </GlassIconButton>
      ) : (
        <GlassIconButton
          onClick={() => service.start()}
          disabled={service.isOperating}
          title={t("Start")}
        >
          <Play className="size-4" />
        </GlassIconButton>
      )}
    </div>
  ) : (
    <GlassIconButton
      onClick={() => setSettingsDialogMode("install")}
      disabled={service.isOperating}
      title={t("Install")}
    >
      <Download className="size-4" />
    </GlassIconButton>
  );

  const Icon = config.icon;

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={config.serviceName} actions={isNative && toolbarActions} />
      <div
        className={`flex-1 overflow-y-auto px-2 space-y-4 ${isInstalled ? "flex flex-col min-h-0" : ""}`}
      >
        <ErrorBanner error={service.error} onDismiss={service.resetError} />

        {host === "pod" && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
            <Info className="size-4 shrink-0 mt-0.5" />
            <span>
              {t(
                "{{service}} has no native build on this system: it runs in the pod of each project in Container mode that uses it.",
                { service: config.serviceName },
              )}
            </span>
          </div>
        )}

        {isNative && (
          <InstallProgress
            downloadProgress={service.downloadProgress}
            installPhase={service.installPhase}
            isOperating={service.isOperating}
            isInstalled={isInstalled}
          />
        )}

        {!isNative ? null : isInstalled ? (
          <>
            <div className="flex items-center gap-4 text-sm">
              <Badge variant={isRunning ? "default" : "secondary"}>
                {isRunning ? t("Running") : t("Stopped")}
              </Badge>
              {service.status?.config && (
                <>
                  <span className="text-muted-foreground">v{service.status.config.version}</span>
                  {currentPort != null && (
                    <span className="text-muted-foreground">
                      {config.portLabel} {currentPort}
                    </span>
                  )}
                </>
              )}
              {service.status?.updateAvailable && service.status?.latestVersion && (
                <span className="text-xs italic text-muted-foreground">
                  {service.status.latestVersion === service.status.config?.version
                    ? t("Package update available")
                    : `(${service.status.config?.version} → ${service.status.latestVersion})`}
                </span>
              )}
            </div>
            <LogsViewer logs={logs} onClear={clearLogs} />
          </>
        ) : (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">
                <Icon />
              </EmptyMedia>
              <EmptyTitle>{config.emptyTitle}</EmptyTitle>
              <EmptyDescription>
                {config.emptyDescription}{" "}
                <a
                  href={config.learnMoreUrl}
                  target="_blank"
                  rel="noopener noreferrer"
                  className="underline hover:text-foreground"
                >
                  {t("Learn more")}
                </a>
              </EmptyDescription>
            </EmptyHeader>
          </Empty>
        )}
      </div>

      <ConfirmDeleteDialog
        open={showRemoveDialog}
        onOpenChange={setShowRemoveDialog}
        title={t("Remove {{name}}", { name: config.serviceName })}
        description={config.removeDescription}
        itemLabel={config.serviceName}
        onConfirm={handleRemove}
      />

      <SingletonServiceSettingsDialog
        open={settingsDialogMode !== null}
        onOpenChange={(open) => !open && setSettingsDialogMode(null)}
        mode={settingsDialogMode ?? "install"}
        serviceName={config.serviceName}
        portLabel={config.portLabel}
        defaultPort={
          settingsDialogMode === "config" && currentPort != null ? currentPort : config.defaultPort
        }
        defaultAutoStart={
          settingsDialogMode === "config" && service.status?.config
            ? service.status.config.autoStart
            : true
        }
        onSubmit={settingsDialogMode === "install" ? handleInstall : handleUpdateConfig}
        isSubmitting={service.isOperating}
        portHint={config.portHint}
      />

      {isNative && (
        <EnvVariablesDialog
          open={showEnvDialog}
          onOpenChange={setShowEnvDialog}
          serviceName={config.serviceName}
          env={config.env}
          note={config.envNote}
        />
      )}
    </div>
  );
}
