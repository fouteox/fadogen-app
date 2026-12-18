import { createFileRoute } from "@tanstack/react-router";
import { ServerDetail } from "@/components/servers/server-detail";
import { serverQueries } from "@/lib/queries/servers";

export const Route = createFileRoute("/servers/$id")({
  loader: ({ context: { queryClient } }) =>
    queryClient.query({ ...serverQueries.list(), staleTime: "static" }),
  component: ServerDetailPage,
});

function ServerDetailPage() {
  const { id } = Route.useParams();
  return <ServerDetail id={id} />;
}
