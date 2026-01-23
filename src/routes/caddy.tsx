import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/caddy")({
  component: CaddyPage,
});

function CaddyPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Caddy" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Caddy web server configuration coming soon...
        </p>
      </div>
    </div>
  );
}
