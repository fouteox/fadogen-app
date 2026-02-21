import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Gauge } from "lucide-react";
import { ServiceListPage } from "@/components/service-list-page";
import { ensureDatastoreData } from "@/lib/queries/datastore";
import { SERVICE_CATEGORY } from "@/types";

function CachesPage() {
  const { t } = useTranslation();
  return (
    <ServiceListPage
      category={SERVICE_CATEGORY.CACHE}
      title={t("Caches")}
      emptyIcon={<Gauge />}
      emptyTitle={t("Local Cache Servers")}
      emptyDescription={t(
        "Install and manage local cache servers like Redis and Valkey for your development environment.",
      )}
      detailRoute="/caches"
    />
  );
}

export const Route = createFileRoute("/caches/")({
  loader: ({ context: { queryClient } }) => ensureDatastoreData(queryClient),
  component: CachesPage,
});
