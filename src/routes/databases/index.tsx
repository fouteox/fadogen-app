import { createFileRoute } from "@tanstack/react-router";
import { Database } from "lucide-react";
import { ServiceListPage } from "@/components/service-list-page";
import { SERVICE_CATEGORY } from "@/types";

export const Route = createFileRoute("/databases/")({
  component: () => (
    <ServiceListPage
      category={SERVICE_CATEGORY.DATABASE}
      title="Databases"
      emptyIcon={<Database />}
      emptyTitle="Local Database Servers"
      emptyDescription="Install and manage local database servers like MariaDB, MySQL, and PostgreSQL for your development environment."
      detailRoute="/databases"
    />
  ),
});
