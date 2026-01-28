import { createFileRoute, useParams } from "@tanstack/react-router";
import { ServiceDetailPage } from "@/components/service-detail-page";

export const Route = createFileRoute("/databases/$id")({
  component: DatabaseDetail,
});

function DatabaseDetail() {
  const { id } = useParams({ from: "/databases/$id" });
  return <ServiceDetailPage id={id} backRoute="/databases" />;
}
