import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { Plus, RefreshCw } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
import { DockerModeWarning } from "@/components/docker-mode-warning";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServiceRow } from "@/components/service-row";
import { AddServiceDialog } from "@/components/add-service-dialog";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { useDatastore } from "@/hooks/queries/use-datastore";
import { useModeStatus } from "@/hooks/queries/use-mode";
import { cn } from "@/lib/utils";
import {
  DEV_MODE,
  SERVICE_CATEGORY,
  type AvailableServiceVersion,
  type ServiceCategory,
} from "@/types";

interface ServiceListPageProps {
  category: ServiceCategory;
  title: string;
  emptyIcon: React.ReactNode;
  emptyTitle: string;
  emptyDescription: string;
  detailRoute: "/databases" | "/caches";
}

export function ServiceListPage({
  category,
  title,
  emptyIcon,
  emptyTitle,
  emptyDescription,
  detailRoute,
}: ServiceListPageProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const {
    isRefreshing,
    isAnyOperating,
    availableServices,
    refresh,
    install,
    update,
    databases,
    caches,
  } = useDatastore();

  const modeStatus = useModeStatus();
  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;

  const services = category === SERVICE_CATEGORY.DATABASE ? databases : caches;
  const [showAddDialog, setShowAddDialog] = useState(false);

  const handleInstall = (service: AvailableServiceVersion, port: number, autoStart: boolean) => {
    install(service, port, autoStart);
    setShowAddDialog(false);
    navigate({
      to: `${detailRoute}/$id`,
      params: { id: `${service.serviceType}-${service.major}` },
    });
  };

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={title}
        actions={
          <>
            <GlassIconButton
              onClick={() => refresh(category)}
              disabled={isRefreshing || isAnyOperating}
              title={t("Refresh")}
            >
              <RefreshCw className={cn("size-4", isRefreshing && "animate-spin")} />
            </GlassIconButton>
            <GlassIconButton
              onClick={() => setShowAddDialog(true)}
              disabled={isAnyOperating || isDockerMode}
              title={t("Add")}
            >
              <Plus className="size-4" />
            </GlassIconButton>
          </>
        }
      />
      <div className="flex-1 overflow-y-auto px-2">
        {isDockerMode && (
          <div className="mb-2">
            <DockerModeWarning name={title} />
          </div>
        )}
        {services.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">{emptyIcon}</EmptyMedia>
              <EmptyTitle>{emptyTitle}</EmptyTitle>
              <EmptyDescription>{emptyDescription}</EmptyDescription>
            </EmptyHeader>
          </Empty>
        ) : (
          <div className="space-y-2">
            {services.map((service) => (
              <ServiceRow
                key={service.id}
                service={service}
                onUpdate={() => update(service.id)}
                onClick={() => navigate({ to: `${detailRoute}/$id`, params: { id: service.id } })}
              />
            ))}
          </div>
        )}
      </div>

      <AddServiceDialog
        open={showAddDialog}
        onOpenChange={setShowAddDialog}
        category={category}
        availableServices={availableServices}
        onInstall={handleInstall}
        isInstalling={isAnyOperating}
      />
    </div>
  );
}
