import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { Play, Square, Trash2, AlertTriangle, Loader2, Pencil, X, FileCode } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServiceLogs } from "@/components/service-logs";
import { ServiceConfigDialog } from "@/components/service-config-dialog";
import { ServiceCredentialsDialog } from "@/components/service-credentials-dialog";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import { Progress } from "@/components/ui/progress";
import { useDatastore } from "@/hooks/queries/use-datastore";
import { useModeStatus } from "@/hooks/queries/use-mode";
import { cn } from "@/lib/utils";
import { SERVICE_STATUS, DEV_MODE, type ServiceStatus } from "@/types";

function getStatusLabel(status: ServiceStatus, t: (key: string) => string): string {
  switch (status) {
    case SERVICE_STATUS.RUNNING:
      return t("Running");
    case SERVICE_STATUS.ERROR:
      return t("Error");
    default:
      return t("Stopped");
  }
}

interface ServiceDetailPageProps {
  id: string;
  backRoute: "/databases" | "/caches";
}

export function ServiceDetailPage({ id, backRoute }: ServiceDetailPageProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const {
    serviceErrors,
    downloadProgress,
    getServiceById,
    start,
    stop,
    updateConfig,
    remove,
    clearServiceError,
    isServiceOperating,
  } = useDatastore();

  const modeStatus = useModeStatus();
  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;

  const service = getServiceById(id);
  const isOperating = isServiceOperating(id);
  const [showConfigDialog, setShowConfigDialog] = useState(false);
  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const [showCredentialsDialog, setShowCredentialsDialog] = useState(false);
  const [deleteData, setDeleteData] = useState(false);

  const handleSaveConfig = async (port: number, autoStart: boolean) => {
    await updateConfig(id, port, autoStart);
  };

  const handleRemove = () => {
    remove(id, deleteData);
    setDeleteData(false);
    navigate({ to: backRoute });
  };

  const serviceError = serviceErrors[id];
  const errorBanner = serviceError && (
    <div className="flex items-center gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
      <AlertTriangle className="size-4 shrink-0" />
      <span className="flex-1">{serviceError}</span>
      <button
        onClick={() => clearServiceError(id)}
        className="shrink-0 text-destructive/70 hover:text-destructive"
      >
        <X className="size-4" />
      </button>
    </div>
  );

  if (!service) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar title={t("Loading...")} showBack onBack={() => navigate({ to: backRoute })} />
        <div className="flex-1 px-2">
          <Skeleton className="h-32 w-full rounded-lg" />
        </div>
      </div>
    );
  }

  if (service.status === SERVICE_STATUS.INSTALLING) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar
          title={`${service.displayName} ${service.major}`}
          showBack
          onBack={() => navigate({ to: backRoute })}
        />
        <div className="flex-1 overflow-y-auto px-2 space-y-6">
          {errorBanner}
          <div className="rounded-lg border p-4 space-y-4">
            <div className="flex items-center gap-3">
              <h3 className="font-medium">{t("Installation in Progress")}</h3>
              <Badge className="bg-info/15 text-info">{t("Installing")}</Badge>
            </div>
            {downloadProgress?.serviceId === service.id ? (
              <div className="space-y-2">
                <div className="flex justify-between text-sm text-muted-foreground">
                  <span>{t("Downloading...")}</span>
                  <span>{downloadProgress.percentage}%</span>
                </div>
                <Progress value={downloadProgress.percentage} />
              </div>
            ) : (
              <div className="flex items-center gap-2">
                <Loader2 className="size-4 animate-spin" />
                <span className="text-sm text-muted-foreground">{t("Preparing...")}</span>
              </div>
            )}
          </div>
        </div>
      </div>
    );
  }

  const toolbarActions = (
    <div className="flex items-center gap-1">
      <GlassIconButton
        onClick={() => setShowRemoveDialog(true)}
        disabled={isOperating || service.status === SERVICE_STATUS.RUNNING}
        title={t("Remove")}
      >
        <Trash2 className="size-4" />
      </GlassIconButton>

      <GlassIconButton
        onClick={() => setShowCredentialsDialog(true)}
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

      {service.status === SERVICE_STATUS.RUNNING ? (
        <GlassIconButton
          onClick={() => stop(id)}
          disabled={isOperating || isDockerMode}
          title={t("Stop")}
        >
          <Square className="size-4" />
        </GlassIconButton>
      ) : (
        <GlassIconButton
          onClick={() => start(id)}
          disabled={isOperating || isDockerMode}
          title={t("Start")}
        >
          <Play className="size-4" />
        </GlassIconButton>
      )}
    </div>
  );

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={`${service.displayName} ${service.major}`}
        showBack
        onBack={() => navigate({ to: backRoute })}
        actions={toolbarActions}
      />
      <div className="flex-1 overflow-y-auto px-2 space-y-6">
        {errorBanner}

        {isDockerMode && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>
              {t(
                "{{name}} is not available in Docker mode. Each project manages its own services via docker.",
                { name: service.displayName },
              )}
            </span>
          </div>
        )}

        <div className="flex items-center gap-4 text-sm">
          <Badge
            variant={service.status === SERVICE_STATUS.RUNNING ? "default" : "secondary"}
            className={cn(
              service.status === SERVICE_STATUS.RUNNING && "bg-success/15 text-success",
              service.status === SERVICE_STATUS.ERROR && "bg-destructive/15 text-destructive",
            )}
          >
            {getStatusLabel(service.status, t)}
          </Badge>
          <span className="text-muted-foreground">v{service.minor}</span>
          <span className="text-muted-foreground">
            {t("Port")} {service.port}
          </span>
        </div>

        <ServiceLogs serviceId={id} />
      </div>

      <ConfirmDeleteDialog
        open={showRemoveDialog}
        onOpenChange={setShowRemoveDialog}
        title={t("Remove Service")}
        description={t("Are you sure you want to remove this service?")}
        itemLabel={`${service.displayName} ${service.major}`}
        onConfirm={handleRemove}
      >
        <div className="flex items-center gap-2">
          <Checkbox
            id="delete-data"
            checked={deleteData}
            onCheckedChange={(checked) => setDeleteData(checked === true)}
          />
          <Label htmlFor="delete-data" className="text-sm font-normal">
            {t("Also delete all data")}
          </Label>
        </div>
      </ConfirmDeleteDialog>

      <ServiceConfigDialog
        open={showConfigDialog}
        onOpenChange={setShowConfigDialog}
        service={service}
        onSave={handleSaveConfig}
        isOperating={isOperating}
      />

      <ServiceCredentialsDialog
        open={showCredentialsDialog}
        onOpenChange={setShowCredentialsDialog}
        serviceId={id}
        serviceName={`${service.displayName} ${service.major}`}
      />
    </div>
  );
}
