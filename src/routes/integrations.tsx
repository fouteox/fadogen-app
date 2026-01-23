import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/integrations")({
  component: IntegrationsPage,
});

function IntegrationsPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Integrations" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Integration management coming soon...
        </p>
      </div>
    </div>
  );
}
