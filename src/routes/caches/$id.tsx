import { createFileRoute, useParams } from "@tanstack/react-router";
import { ServiceDetailPage } from "@/components/service-detail-page";

export const Route = createFileRoute("/caches/$id")({
  component: CacheDetail,
});

function CacheDetail() {
  const { id } = useParams({ from: "/caches/$id" });
  return <ServiceDetailPage id={id} backRoute="/caches" />;
}
