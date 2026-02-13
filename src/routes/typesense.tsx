import { useState, useEffect } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { platform } from "@tauri-apps/plugin-os";
import { Toolbar } from "@/components/Toolbar";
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
import { Skeleton } from "@/components/ui/skeleton";
import {
  AlertTriangle,
  ArrowDownCircle,
  Download,
  FileCode,
  Loader2,
  Pencil,
  Play,
  Search,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  installTypesense,
  removeTypesense,
  startTypesense,
  stopTypesense,
  updateTypesenseConfig,
  getTypesenseLogs,
  clearTypesenseLogs,
  updateTypesense,
} from "@/lib/api";
import { useModeStore } from "@/stores/mode";
import { useTypesenseStore } from "@/stores/typesense";
import { getErrorMessage } from "@/lib/utils";
import { DEV_MODE, type TypesenseDownloadProgress } from "@/types";

export const Route = createFileRoute("/typesense")({
  component: TypesensePage,
});

function TypesensePage() {
  const { t } = useTranslation();
  const { status: modeStatus } = useModeStore();
  const { status, isLoading, isOperating, error, initialize, refresh, setStatus, setError, setOperating } = useTypesenseStore();
  const [downloadProgress, setDownloadProgress] = useState<TypesenseDownloadProgress | null>(null);
  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const [settingsDialogMode, setSettingsDialogMode] = useState<"install" | "config" | null>(null);
  const [showEnvDialog, setShowEnvDialog] = useState(false);
  const [isWindows, setIsWindows] = useState(false);

  useEffect(() => {
    const checkPlatform = async () => {
      const os = platform();
      setIsWindows(os === "windows");
    };
    checkPlatform();
  }, []);

  useEffect(() => {
    initialize();
  }, [initialize]);

  useEffect(() => {
    let unlisten: UnlistenFn | null = null;

    const setupListener = async () => {
      unlisten = await listen<TypesenseDownloadProgress>("typesense:download_progress", (event) => {
        setDownloadProgress(event.payload);
      });
    };

    setupListener();

    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const handleInstall = async (port: number, autoStart: boolean) => {
    setSettingsDialogMode(null);
    setOperating(true);
    setError(null);
    try {
      const response = await installTypesense(port, autoStart);
      setStatus(response);
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setOperating(false);
      setDownloadProgress(null);
    }
  };

  const handleUpdateConfig = async (port: number, autoStart: boolean) => {
    setOperating(true);
    setError(null);
    try {
      await updateTypesenseConfig(port, autoStart);
      await refresh();
      setSettingsDialogMode(null);
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setOperating(false);
    }
  };

  const handleRemove = async () => {
    setOperating(true);
    setError(null);
    try {
      await removeTypesense();
      await refresh();
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setOperating(false);
      setShowRemoveDialog(false);
    }
  };

  const handleStart = async () => {
    setOperating(true);
    setError(null);
    try {
      await startTypesense();
      await refresh();
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setOperating(false);
    }
  };

  const handleStop = async () => {
    setOperating(true);
    setError(null);
    try {
      await stopTypesense();
      await refresh();
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setOperating(false);
    }
  };

  const handleUpdate = async () => {
    setOperating(true);
    setError(null);
    try {
      const response = await updateTypesense();
      setStatus(response);
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setOperating(false);
      setDownloadProgress(null);
    }
  };

  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;
  const isInstalled = status?.status !== "not_installed";
  const isRunning = status?.status === "running";
  const isDisabled = isWindows || isDockerMode;

  const toolbarActions = isInstalled ? (
    <div className="flex items-center gap-1">
      {status?.updateAvailable && (
        <GlassIconButton
          onClick={handleUpdate}
          disabled={isOperating || isDisabled}
          title={t("Update")}
        >
          <ArrowDownCircle className="size-4 text-warning" />
        </GlassIconButton>
      )}
      <GlassIconButton
        onClick={() => setShowRemoveDialog(true)}
        disabled={isOperating || isRunning}
        title={t("Remove")}
      >
        <Trash2 className="size-4" />
      </GlassIconButton>
      <GlassIconButton
        onClick={() => setShowEnvDialog(true)}
        title={t("Environment Variables")}
      >
        <FileCode className="size-4" />
      </GlassIconButton>
      <GlassIconButton
        onClick={() => setSettingsDialogMode("config")}
        disabled={isOperating}
        title={t("Configuration")}
      >
        <Pencil className="size-4" />
      </GlassIconButton>
      {isRunning ? (
        <GlassIconButton
          onClick={handleStop}
          disabled={isOperating || isDisabled}
          title={t("Stop")}
        >
          <Square className="size-4" />
        </GlassIconButton>
      ) : (
        <GlassIconButton
          onClick={handleStart}
          disabled={isOperating || isDisabled}
          title={t("Start")}
        >
          <Play className="size-4" />
        </GlassIconButton>
      )}
    </div>
  ) : (
    <GlassIconButton
      onClick={() => setSettingsDialogMode("install")}
      disabled={isOperating || isDisabled}
      title={t("Install")}
    >
      <Download className="size-4" />
    </GlassIconButton>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Typesense")}
        actions={!isLoading && !isWindows && toolbarActions}
      />
      <div className="flex-1 overflow-y-auto px-2 space-y-4">
        {error && (
          <div className="flex items-center gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0" />
            <span className="flex-1">{error}</span>
            <button
              onClick={() => setError(null)}
              className="shrink-0 text-destructive/70 hover:text-destructive"
            >
              <X className="size-4" />
            </button>
          </div>
        )}

        {isWindows && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>
              {t("Typesense is not available on Windows. Only macOS and Linux are supported.")}
            </span>
          </div>
        )}

        {isDockerMode && !isWindows && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>
              {t("{{name}} is not available in Docker mode. Each project manages its own services via docker.", { name: "Typesense" })}
            </span>
          </div>
        )}

        {isLoading ? (
          <div className="space-y-2">
            <Skeleton className="h-8 w-48 rounded-lg" />
            <Skeleton className="h-64 w-full rounded-lg" />
          </div>
        ) : (
          <>
            {downloadProgress ? (
              <div className="rounded-lg border p-4 space-y-2">
                <div className="flex justify-between text-sm text-muted-foreground">
                  <span>{t("Downloading...")}</span>
                  <span>{downloadProgress.percentage}%</span>
                </div>
                <Progress value={downloadProgress.percentage} />
              </div>
            ) : isOperating && !isInstalled ? (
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
                  {status?.config && (
                    <>
                      <span className="text-muted-foreground">v{status.config.version}</span>
                      <span className="text-muted-foreground">{t("Port")} {status.config.port}</span>
                    </>
                  )}
                  {status?.updateAvailable && status?.latestVersion && (
                    <span className="text-xs italic text-muted-foreground">
                      ({status.config?.version} → {status.latestVersion})
                    </span>
                  )}
                </div>
                <LogsViewer
                  getLogs={getTypesenseLogs}
                  clearLogs={clearTypesenseLogs}
                  eventChannel="typesense:log"
                />
              </>
            ) : !isWindows ? (
              <Empty className="border">
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <Search />
                  </EmptyMedia>
                  <EmptyTitle>{t("Typesense Search Server")}</EmptyTitle>
                  <EmptyDescription>
                    {t("A fast, typo-tolerant search engine for local development. Perfect for testing Laravel Scout, full-text search, and autocomplete features.")}{" "}
                    <a
                      href="https://typesense.org/"
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      {t("Learn more")}
                    </a>
                  </EmptyDescription>
                </EmptyHeader>
              </Empty>
            ) : null}
          </>
        )}
      </div>

      <ConfirmDeleteDialog
        open={showRemoveDialog}
        onOpenChange={setShowRemoveDialog}
        title={t("Remove Typesense")}
        description={t("Are you sure you want to remove Typesense? This will delete all indexed data. This action cannot be undone.")}
        itemLabel="Typesense"
        onConfirm={handleRemove}
      />

      <SingletonServiceSettingsDialog
        open={settingsDialogMode !== null}
        onOpenChange={(open) => !open && setSettingsDialogMode(null)}
        mode={settingsDialogMode ?? "install"}
        serviceName="Typesense"
        portLabel={t("Port")}
        defaultPort={settingsDialogMode === "config" && status?.config ? status.config.port : 8108}
        defaultAutoStart={settingsDialogMode === "config" && status?.config ? status.config.autoStart : true}
        onSubmit={settingsDialogMode === "install" ? handleInstall : handleUpdateConfig}
        isSubmitting={isOperating}
      />

      <EnvVariablesDialog
        open={showEnvDialog}
        onOpenChange={setShowEnvDialog}
        serviceName="Typesense"
        envVariables={TYPESENSE_ENV_VARIABLES}
      />
    </div>
  );
}

const TYPESENSE_ENV_VARIABLES = `TYPESENSE_API_KEY=fadogen-typesense-key
TYPESENSE_HOST=typesense.dev.localhost
TYPESENSE_PORT=443
TYPESENSE_PROTOCOL=https`;
