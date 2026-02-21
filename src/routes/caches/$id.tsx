import { createFileRoute, useParams } from "@tanstack/react-router";
import { ServiceDetailPage } from "@/components/service-detail-page";
import { ensureDatastoreData } from "@/lib/queries/datastore";

export const Route = createFileRoute("/caches/$id")({
  loader: ({ context: { queryClient } }) => ensureDatastoreData(queryClient),
  component: CacheDetail,
});

function CacheDetail() {
  const { id } = useParams({ from: "/caches/$id" });
  return <ServiceDetailPage id={id} backRoute="/caches" />;
}
