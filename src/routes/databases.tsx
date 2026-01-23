import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/databases")({
  component: DatabasesPage,
});

function DatabasesPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Databases" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Database management coming soon...
        </p>
      </div>
    </div>
  );
}
