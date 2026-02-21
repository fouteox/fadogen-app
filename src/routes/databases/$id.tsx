import { createFileRoute, useParams } from "@tanstack/react-router";
import { ServiceDetailPage } from "@/components/service-detail-page";
import { ensureDatastoreData } from "@/lib/queries/datastore";

export const Route = createFileRoute("/databases/$id")({
  loader: ({ context: { queryClient } }) => ensureDatastoreData(queryClient),
  component: DatabaseDetail,
});

function DatabaseDetail() {
  const { id } = useParams({ from: "/databases/$id" });
  return <ServiceDetailPage id={id} backRoute="/databases" />;
}
