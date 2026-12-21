import { Button } from "@/components/ui/button";
import { useNavigate } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { useState } from "react";
import { Plus, RefreshCw } from "lucide-react";
import { Toolbar } from "@/components/toolbar";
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
import { cn } from "@/lib/utils";
import { SERVICE_CATEGORY, type AvailableServiceVersion, type ServiceCategory } from "@/types";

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
            {services.length > 0 && (
              <GlassIconButton
                onClick={() => setShowAddDialog(true)}
                disabled={isAnyOperating}
                title={t("Add")}
              >
                <Plus className="size-4" />
              </GlassIconButton>
            )}
          </>
        }
      />
      <div className="flex-1 overflow-y-auto p-4">
        {services.length === 0 ? (
          <Empty className="border">
            <EmptyHeader>
              <EmptyMedia variant="icon">{emptyIcon}</EmptyMedia>
              <EmptyTitle>{emptyTitle}</EmptyTitle>
              <EmptyDescription>{emptyDescription}</EmptyDescription>
            </EmptyHeader>
            <Button onClick={() => setShowAddDialog(true)} disabled={isAnyOperating}>
              <Plus className="size-4" />
              {category === SERVICE_CATEGORY.DATABASE ? t("Add Database") : t("Add Cache")}
            </Button>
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
