import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/servers")({
  component: ServersPage,
});

function ServersPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Servers" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Server management coming soon...
        </p>
      </div>
    </div>
  );
}
