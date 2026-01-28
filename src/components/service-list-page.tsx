import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { Plus, RefreshCw, AlertTriangle } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import { GlassIconButton } from "@/components/GlassIconButton";
import { ServiceRow } from "@/components/service-row";
import { AddServiceDialog } from "@/components/add-service-dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { useDatastoreStore } from "@/stores/datastore";
import { cn } from "@/lib/utils";
import { SERVICE_CATEGORY, type AvailableServiceVersion, type ServiceCategory } from "@/types";

interface ServiceListPageProps {
  category: ServiceCategory;
  title: string;
  emptyMessage: string;
  emptyAction: string;
  detailRoute: "/databases" | "/caches";
}

export function ServiceListPage({
  category,
  title,
  emptyMessage,
  emptyAction,
  detailRoute,
}: ServiceListPageProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const {
    isLoading,
    isRefreshing,
    isOperating,
    error,
    availableServices,
    refresh,
    install,
    getDatabases,
    getCaches,
  } = useDatastoreStore();

  const services = category === SERVICE_CATEGORY.DATABASE ? getDatabases() : getCaches();
  const [showAddDialog, setShowAddDialog] = useState(false);

  const handleInstall = (service: AvailableServiceVersion, port: number, autoStart: boolean) => {
    install(service, port, autoStart);
    setShowAddDialog(false);
    navigate({ to: `${detailRoute}/$id`, params: { id: `${service.serviceType}-${service.major}` } });
  };

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar
        title={t(title)}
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
              disabled={isOperating}
              title={t("Add")}
            >
              <Plus className="size-4" />
            </GlassIconButton>
          </>
        }
      />
      <div className="flex-1 overflow-y-auto px-2">
        {error && (
          <div className="mb-4 flex items-start gap-2 rounded-md bg-destructive/10 p-3 text-sm text-destructive">
            <AlertTriangle className="size-4 shrink-0 mt-0.5" />
            <span>{error}</span>
          </div>
        )}

        {isLoading ? (
          <div className="space-y-2">
            <Skeleton className="h-14 w-full rounded-lg" />
            <Skeleton className="h-14 w-full rounded-lg" />
            <Skeleton className="h-14 w-full rounded-lg" />
          </div>
        ) : services.length === 0 ? (
          <div className="flex flex-col items-center justify-center py-12 text-center">
            <p className="text-muted-foreground mb-4">
              {t(emptyMessage)}
            </p>
            <button
              onClick={() => setShowAddDialog(true)}
              className="text-primary hover:underline"
            >
              {t(emptyAction)}
            </button>
          </div>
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
