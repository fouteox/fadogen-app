import { createFileRoute } from "@tanstack/react-router";
import { Gauge } from "lucide-react";
import { ServiceListPage } from "@/components/service-list-page";
import { SERVICE_CATEGORY } from "@/types";

export const Route = createFileRoute("/caches/")({
  component: () => (
    <ServiceListPage
      category={SERVICE_CATEGORY.CACHE}
      title="Caches"
      emptyIcon={<Gauge />}
      emptyTitle="Local Cache Servers"
      emptyDescription="Install and manage local cache servers like Redis and Valkey for your development environment."
      detailRoute="/caches"
    />
  ),
});
