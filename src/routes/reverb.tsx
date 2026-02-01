import { useState, useEffect, useCallback } from "react";
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { LogsViewer } from "@/components/logs-viewer";
import { EnvVariablesDialog } from "@/components/env-variables-dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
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
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  AlertTriangle,
  ArrowDownCircle,
  Download,
  FileCode,
  Pencil,
  Play,
  Radio,
  Square,
  Trash2,
  X,
} from "lucide-react";
import {
  getReverbStatus,
  installReverb,
  removeReverb,
  startReverb,
  stopReverb,
  updateReverbConfig,
  getReverbLogs,
  clearReverbLogs,
  updateReverb,
} from "@/lib/api";
import { useModeStore } from "@/stores/mode";
import { getErrorMessage } from "@/lib/utils";
import { DEV_MODE, type ReverbStatusResponse, type ReverbDownloadProgress } from "@/types";

export const Route = createFileRoute("/reverb")({
  component: ReverbPage,
});

function ReverbPage() {
  const { t } = useTranslation();
  const { status: modeStatus } = useModeStore();
  const [status, setStatus] = useState<ReverbStatusResponse | null>(null);
  const [isLoading, setIsLoading] = useState(true);
  const [isOperating, setIsOperating] = useState(false);
  const [downloadProgress, setDownloadProgress] = useState<ReverbDownloadProgress | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const [showConfigDialog, setShowConfigDialog] = useState(false);
  const [showEnvDialog, setShowEnvDialog] = useState(false);

  const loadStatus = useCallback(async () => {
    try {
      const response = await getReverbStatus();
      setStatus(response);
      setError(null);
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setIsLoading(false);
    }
  }, [t]);

  useEffect(() => {
    loadStatus();
  }, [loadStatus]);

  useEffect(() => {
    let unlisten: UnlistenFn | null = null;

    const setupListener = async () => {
      unlisten = await listen<ReverbDownloadProgress>("reverb:download_progress", (event) => {
        setDownloadProgress(event.payload);
      });
    };

    setupListener();

    return () => {
      if (unlisten) unlisten();
    };
  }, []);

  const handleInstall = async () => {
    setIsOperating(true);
    setError(null);
    try {
      const response = await installReverb();
      setStatus(response);
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setIsOperating(false);
      setDownloadProgress(null);
    }
  };

  const handleRemove = async () => {
    setIsOperating(true);
    setError(null);
    try {
      await removeReverb();
      await loadStatus();
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setIsOperating(false);
      setShowRemoveDialog(false);
    }
  };

  const handleStart = async () => {
    setIsOperating(true);
    setError(null);
    try {
      await startReverb();
      await loadStatus();
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setIsOperating(false);
    }
  };

  const handleStop = async () => {
    setIsOperating(true);
    setError(null);
    try {
      await stopReverb();
      await loadStatus();
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setIsOperating(false);
    }
  };

  const handleUpdate = async () => {
    setIsOperating(true);
    setError(null);
    try {
      const response = await updateReverb();
      setStatus(response);
    } catch (err) {
      setError(getErrorMessage(err, t("An error occurred. Please try again.")));
    } finally {
      setIsOperating(false);
      setDownloadProgress(null);
    }
  };

  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;
  const isInstalled = status?.status !== "not_installed";
  const isRunning = status?.status === "running";

  const toolbarActions = isInstalled ? (
    <div className="flex items-center gap-1">
      {status?.updateAvailable && (
        <GlassIconButton
          onClick={handleUpdate}
          disabled={isOperating || isDockerMode}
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
        onClick={() => setShowConfigDialog(true)}
        disabled={isOperating}
        title={t("Configuration")}
      >
        <Pencil className="size-4" />
      </GlassIconButton>
      {isRunning ? (
        <GlassIconButton
          onClick={handleStop}
          disabled={isOperating || isDockerMode}
          title={t("Stop")}
        >
          <Square className="size-4" />
        </GlassIconButton>
      ) : (
        <GlassIconButton
          onClick={handleStart}
          disabled={isOperating || isDockerMode}
          title={t("Start")}
        >
          <Play className="size-4" />
        </GlassIconButton>
      )}
    </div>
  ) : (
    <GlassIconButton
      onClick={handleInstall}
      disabled={isOperating || isDockerMode}
      title={t("Install")}
    >
      <Download className="size-4" />
    </GlassIconButton>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t("Reverb")}
        actions={!isLoading && toolbarActions}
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

        {isDockerMode && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>
              {t("Reverb is not available in Docker mode. Each project manages its own Reverb instance via docker-compose.")}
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
            {downloadProgress && (
              <div className="rounded-lg border p-4 space-y-2">
                <div className="flex justify-between text-sm text-muted-foreground">
                  <span>{t("Downloading...")}</span>
                  <span>{downloadProgress.percentage}%</span>
                </div>
                <Progress value={downloadProgress.percentage} />
              </div>
            )}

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
                  getLogs={getReverbLogs}
                  clearLogs={clearReverbLogs}
                  eventChannel="reverb:log"
                />
              </>
            ) : (
              <Empty className="border">
                <EmptyHeader>
                  <EmptyMedia variant="icon">
                    <Radio />
                  </EmptyMedia>
                  <EmptyTitle>{t("Laravel Reverb")}</EmptyTitle>
                  <EmptyDescription>
                    {t("A WebSocket server for real-time communication. Installing via Spin provides a shared instance with automatic HTTPS — no need to run artisan commands per project.")}{" "}
                    <a
                      href="https://laravel.com/docs/reverb"
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      {t("Learn more")}
                    </a>
                  </EmptyDescription>
                </EmptyHeader>
              </Empty>
            )}
          </>
        )}
      </div>

      <ConfirmDeleteDialog
        open={showRemoveDialog}
        onOpenChange={setShowRemoveDialog}
        title={t("Remove Reverb")}
        description={t("Are you sure you want to remove Reverb? This action cannot be undone.")}
        itemLabel="Reverb"
        onConfirm={handleRemove}
      />

      {status?.config && (
        <ReverbConfigDialog
          open={showConfigDialog}
          onOpenChange={setShowConfigDialog}
          config={status.config}
          onSave={async (port, autoStart) => {
            await updateReverbConfig(port, autoStart);
            await loadStatus();
            setShowConfigDialog(false);
          }}
        />
      )}

      <EnvVariablesDialog
        open={showEnvDialog}
        onOpenChange={setShowEnvDialog}
        serviceName="Reverb"
        envVariables={REVERB_ENV_VARIABLES}
      />
    </div>
  );
}

const REVERB_ENV_VARIABLES = `REVERB_APP_ID=1001
REVERB_APP_KEY=laravel-fadogen
REVERB_APP_SECRET=secret
REVERB_HOST="reverb.dev.localhost"
REVERB_PORT=443
REVERB_SCHEME=https`;

function ReverbConfigDialog({
  open,
  onOpenChange,
  config,
  onSave,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  config: { port: number; autoStart: boolean };
  onSave: (port: number, autoStart: boolean) => Promise<void>;
}) {
  const { t } = useTranslation();
  const [port, setPort] = useState(config.port);
  const [autoStart, setAutoStart] = useState(config.autoStart);
  const [isSaving, setIsSaving] = useState(false);

  useEffect(() => {
    if (open) {
      setPort(config.port);
      setAutoStart(config.autoStart);
    }
  }, [open, config]);

  const handleSave = async () => {
    setIsSaving(true);
    try {
      await onSave(port, autoStart);
    } finally {
      setIsSaving(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t("Reverb Settings")}</DialogTitle>
          <DialogDescription>
            {t("Configure Reverb WebSocket server settings.")}
          </DialogDescription>
        </DialogHeader>

        <div className="space-y-4">
          <div className="space-y-2">
            <Label htmlFor="port">{t("Port")}</Label>
            <Input
              id="port"
              type="number"
              value={port}
              onChange={(e) => setPort(parseInt(e.target.value, 10))}
              min={1}
              max={65535}
            />
          </div>

          <div className="flex items-center justify-between">
            <Label htmlFor="auto-start">{t("Start automatically")}</Label>
            <Switch
              id="auto-start"
              checked={autoStart}
              onCheckedChange={setAutoStart}
            />
          </div>
        </div>

        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            {t("Cancel")}
          </Button>
          <Button onClick={handleSave} disabled={isSaving}>
            {t("Save")}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
