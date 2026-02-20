import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { AlertTriangle, Plus, RefreshCw } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/glass-icon-button";
import { ServiceRow } from "@/components/service-row";
import { AddServiceDialog } from "@/components/add-service-dialog";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Empty,
  EmptyDescription,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
} from "@/components/ui/empty";
import { useDatastoreStore } from "@/stores/datastore";
import { useModeStore } from "@/stores/mode";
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
    isLoading,
    isRefreshing,
    isAnyOperating,
    availableServices,
    refresh,
    install,
    getDatabases,
    getCaches,
  } = useDatastoreStore();

  const { status: modeStatus } = useModeStore();
  const isDockerMode = modeStatus?.currentMode === DEV_MODE.DOCKER;

  const isOperating = isAnyOperating();

  const services = category === SERVICE_CATEGORY.DATABASE ? getDatabases() : getCaches();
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
              disabled={isRefreshing || isOperating}
              title={t("Refresh")}
            >
              <RefreshCw className={cn("size-4", isRefreshing && "animate-spin")} />
            </GlassIconButton>
            <GlassIconButton
              onClick={() => setShowAddDialog(true)}
              disabled={isOperating || isDockerMode}
              title={t("Add")}
            >
              <Plus className="size-4" />
            </GlassIconButton>
          </>
        }
      />
      <div className="flex-1 overflow-y-auto px-2">
        {isDockerMode && (
          <div className="flex items-start gap-2 rounded-md bg-muted p-3 text-sm text-muted-foreground mb-2">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>
              {t(
                "{{name}} is not available in Docker mode. Each project manages its own services via docker.",
                { name: title },
              )}
            </span>
          </div>
        )}
        {isLoading ? (
          <div className="space-y-2">
            <Skeleton className="h-14 w-full rounded-lg" />
            <Skeleton className="h-14 w-full rounded-lg" />
            <Skeleton className="h-14 w-full rounded-lg" />
          </div>
        ) : services.length === 0 ? (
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
        isInstalling={isOperating}
      />
    </div>
  );
}
