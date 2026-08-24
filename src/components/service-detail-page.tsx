import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { Play, Square, Trash2, Pencil, FileCode } from "lucide-react";
import { ErrorBanner } from "@/components/error-banner";
import { ContainerModeWarning } from "@/components/container-mode-warning";
import { Toolbar } from "@/components/toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServiceLogs } from "@/components/service-logs";
import { SingletonServiceSettingsDialog } from "@/components/singleton-service-settings-dialog";
import { EnvVariablesDialog } from "@/components/env-variables-dialog";
import { ConfirmDeleteDialog } from "@/components/confirm-delete-dialog";
import { InstallProgress } from "@/components/install-progress";
import { Checkbox } from "@/components/ui/checkbox";
import { Label } from "@/components/ui/label";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import { useDatastore } from "@/hooks/queries/use-datastore";
import { useIsContainerMode } from "@/hooks/queries/use-mode";
import {
  getServiceStatusLabel,
  getServiceStatusBadgeClasses,
  getServiceStatusBadgeVariant,
  isTransientStatus,
} from "@/lib/service-status";
import { SERVICE_STATUS } from "@/types";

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
    installPhases,
    getServiceById,
    start,
    stop,
    updateConfig,
    remove,
    clearServiceError,
    isServiceOperating,
  } = useDatastore();

  const isContainerMode = useIsContainerMode();

  const service = getServiceById(id);
  const isOperating = isServiceOperating(id);
  const [showConfigDialog, setShowConfigDialog] = useState(false);
  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const [showCredentialsDialog, setShowCredentialsDialog] = useState(false);
  const [deleteData, setDeleteData] = useState(false);

  const handleSaveConfig = (port: number, autoStart: boolean) => {
    updateConfig(id, port, autoStart);
    setShowConfigDialog(false);
  };

  const handleRemove = () => {
    remove(id, deleteData);
    setDeleteData(false);
    navigate({ to: backRoute });
  };

  const serviceError = serviceErrors[id];
  const errorBanner = <ErrorBanner error={serviceError} onDismiss={() => clearServiceError(id)} />;

  if (!service) {
    // No service and an error means the install failed (the optimistic
    // placeholder was rolled back): show the error instead of a skeleton.
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar
          title={serviceError ? t("Installation Failed") : t("Loading...")}
          showBack
          onBack={() => navigate({ to: backRoute })}
        />
        <div className="flex-1 px-2">
          {serviceError ? errorBanner : <Skeleton className="h-32 w-full rounded-lg" />}
        </div>
      </div>
    );
  }

  if (isTransientStatus(service.status)) {
    return (
      <div className="flex flex-1 flex-col">
        <Toolbar
          title={`${service.displayName} ${service.major}`}
          showBack
          onBack={() => navigate({ to: backRoute })}
        />
        <div className="flex-1 overflow-y-auto px-2 space-y-6">
          {errorBanner}
          <div className="space-y-4">
            <div className="flex items-center gap-3">
              <h3 className="font-medium">{t("Installation in Progress")}</h3>
              <Badge className="bg-info/15 text-info">{t("Installing")}</Badge>
            </div>
            <InstallProgress
              downloadProgress={downloadProgress[service.id] ?? null}
              installPhase={installPhases[service.id] ?? null}
              isOperating
              isInstalled={false}
            />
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
          disabled={isOperating || isContainerMode}
          title={t("Stop")}
        >
          <Square className="size-4" />
        </GlassIconButton>
      ) : (
        <GlassIconButton
          onClick={() => start(id)}
          disabled={isOperating || isContainerMode}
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
      <div className="flex flex-1 flex-col min-h-0 overflow-y-auto px-2 space-y-6">
        {errorBanner}

        {isContainerMode && <ContainerModeWarning name={service.displayName} />}

        <div className="flex items-center gap-4 text-sm">
          <Badge
            variant={getServiceStatusBadgeVariant(service.status)}
            className={getServiceStatusBadgeClasses(service.status)}
          >
            {getServiceStatusLabel(service.status)}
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

      <SingletonServiceSettingsDialog
        open={showConfigDialog}
        onOpenChange={setShowConfigDialog}
        mode="config"
        serviceName={`${service.displayName} ${service.major}`}
        defaultPort={service.port}
        defaultAutoStart={service.autoStart}
        serviceId={service.id}
        onSubmit={handleSaveConfig}
        isSubmitting={isOperating}
      />

      <EnvVariablesDialog
        open={showCredentialsDialog}
        onOpenChange={setShowCredentialsDialog}
        serviceId={id}
        serviceName={`${service.displayName} ${service.major}`}
      />
    </div>
  );
}
