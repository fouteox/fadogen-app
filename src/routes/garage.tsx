import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/garage")({
  component: GaragePage,
});

function GaragePage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Garage" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Garage (S3-compatible storage) configuration coming soon...
        </p>
      </div>
    </div>
  );
}
