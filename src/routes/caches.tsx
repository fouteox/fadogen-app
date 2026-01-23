import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/caches")({
  component: CachesPage,
});

function CachesPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Caches" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">Cache management coming soon...</p>
      </div>
    </div>
  );
}
