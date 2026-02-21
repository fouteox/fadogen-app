import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Database } from "lucide-react";
import { ServiceListPage } from "@/components/service-list-page";
import { ensureDatastoreData } from "@/lib/queries/datastore";
import { SERVICE_CATEGORY } from "@/types";

function DatabasesPage() {
  const { t } = useTranslation();
  return (
    <ServiceListPage
      category={SERVICE_CATEGORY.DATABASE}
      title={t("Databases")}
      emptyIcon={<Database />}
      emptyTitle={t("Local Database Servers")}
      emptyDescription={t(
        "Install and manage local database servers like MariaDB, MySQL, and PostgreSQL for your development environment.",
      )}
      detailRoute="/databases"
    />
  );
}

export const Route = createFileRoute("/databases/")({
  loader: ({ context: { queryClient } }) => ensureDatastoreData(queryClient),
  component: DatabasesPage,
});
