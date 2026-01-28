import { createFileRoute } from "@tanstack/react-router";
import { ServiceListPage } from "@/components/service-list-page";
import { SERVICE_CATEGORY } from "@/types";

export const Route = createFileRoute("/caches/")({
  component: () => (
    <ServiceListPage
      category={SERVICE_CATEGORY.CACHE}
      title="Caches"
      emptyMessage="No caches installed"
      emptyAction="Add your first cache"
      detailRoute="/caches"
    />
  ),
});
