import { createFileRoute } from "@tanstack/react-router";
import { ServiceListPage } from "@/components/service-list-page";
import { SERVICE_CATEGORY } from "@/types";

export const Route = createFileRoute("/databases/")({
  component: () => (
    <ServiceListPage
      category={SERVICE_CATEGORY.DATABASE}
      title="Databases"
      emptyMessage="No databases installed"
      emptyAction="Add your first database"
      detailRoute="/databases"
    />
  ),
});
