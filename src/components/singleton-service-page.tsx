import { useState } from "react";
import { useTranslation } from "react-i18next";
import { platform } from "@tauri-apps/plugin-os";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { LogsViewer } from "@/components/logs-viewer";
import { EnvVariablesDialog } from "@/components/env-variables-dialog";
import { SingletonServiceSettingsDialog } from "@/components/singleton-service-settings-dialog";
import { Badge } from "@/components/ui/badge";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { Progress } from "@/components/ui/progress";
import {
  AlertTriangle,
  ArrowDownCircle,
  Download,
  FileCode,
  Loader2,
  Pencil,
  Play,
  Square,
  Trash2,
} from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { DockerModeWarning } from "@/components/docker-mode-warning";
import type { LucideIcon } from "lucide-react";
import {
  useSingletonService,
  type SingletonServiceConfig,
} from "@/hooks/queries/use-singleton-service";
import { useModeStatus } from "@/hooks/queries/use-mode";
import { useQueryLiveLogs } from "@/hooks/use-query-live-logs";
import { getInstallPhaseLabel } from "@/lib/service-status";
import { DEV_MODE } from "@/types";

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

  windowsUnsupported?: boolean;
  windowsMessage?: string;

  getPort: (status: TStatus) => number | null;

  emptyTitle: string;
  emptyDescription: string;
  learnMoreUrl: string;

  removeDescription: string;

  envVariables: string;
}

export function SingletonServicePage<TStatus extends BaseSingletonStatus>({
  config,
}: {
  config: SingletonServicePageConfig<TStatus>;
}) {
  const { t } = useTranslation();
  const modeStatus = useModeStatus();
  const service = useSingletonService(config);
  const isInstalled = service.status?.status !== "not_installed";
  const { logs, clearLogs } = useQueryLiveLogs({
    queryKey: config.logsQueryKey,
    queryFn: config.getLogs,
    eventChannel: config.logEventChannel,
    clearFn: config.clearLogs,
    enabled: isInstalled,
  });

  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const [settingsDialogMode, setSettingsDialogMode] = useState<"install" | "config" | null>(null);
  const [showEnvDialog, setShowEnvDialog] = useState(false);

  const isWindows = config.windowsUnsupported === true && platform() === "windows";
  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;
  const isRunning = service.status?.status === "running";
  const isDisabled = isWindows || isDockerMode;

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
      {service.status?.updateAvailable && (
        <GlassIconButton
          onClick={() => service.update()}
          disabled={service.isOperating || isDisabled}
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
          disabled={service.isOperating || isDisabled}
          title={t("Stop")}
        >
          <Square className="size-4" />
        </GlassIconButton>
      ) : (
        <GlassIconButton
          onClick={() => service.start()}
          disabled={service.isOperating || isDisabled}
          title={t("Start")}
        >
          <Play className="size-4" />
        </GlassIconButton>
      )}
    </div>
  ) : (
    <GlassIconButton
      onClick={() => setSettingsDialogMode("install")}
      disabled={service.isOperating || isDisabled}
      title={t("Install")}
    >
      <Download className="size-4" />
    </GlassIconButton>
  );

  const Icon = config.icon;

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={config.serviceName} actions={!isWindows && toolbarActions} />
      <div className="flex-1 overflow-y-auto px-2 space-y-4">
        <ErrorBanner error={service.error} onDismiss={service.resetError} />

        {isWindows && config.windowsMessage && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{config.windowsMessage}</span>
          </div>
        )}

        {isDockerMode && !isWindows && <DockerModeWarning name={config.serviceName} />}

        {service.installPhase === "downloading" && service.downloadProgress ? (
          <div className="rounded-lg border p-4 space-y-2">
            <div className="flex justify-between text-sm text-muted-foreground">
              <span>{t("Downloading...")}</span>
              <span>{service.downloadProgress.percentage}%</span>
            </div>
            <Progress value={service.downloadProgress.percentage} />
          </div>
        ) : service.installPhase ? (
          <div className="flex items-center gap-2 rounded-lg border p-4 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" />
            <span>{getInstallPhaseLabel(service.installPhase)}</span>
          </div>
        ) : service.downloadProgress ? (
          <div className="rounded-lg border p-4 space-y-2">
            <div className="flex justify-between text-sm text-muted-foreground">
              <span>{t("Downloading...")}</span>
              <span>{service.downloadProgress.percentage}%</span>
            </div>
            <Progress value={service.downloadProgress.percentage} />
          </div>
        ) : service.isOperating && !isInstalled ? (
          <div className="flex items-center gap-2 rounded-lg border p-4 text-sm text-muted-foreground">
            <Loader2 className="size-4 animate-spin" />
            <span>{t("Installation in progress...")}</span>
          </div>
        ) : null}

        {isInstalled ? (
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
                  ({service.status.config?.version} → {service.status.latestVersion})
                </span>
              )}
            </div>
            <LogsViewer logs={logs} onClear={clearLogs} />
          </>
        ) : !isWindows ? (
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
        ) : null}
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

      <EnvVariablesDialog
        open={showEnvDialog}
        onOpenChange={setShowEnvDialog}
        serviceName={config.serviceName}
        envVariables={config.envVariables}
      />
    </div>
  );
}
