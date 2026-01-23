import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/typesense")({
  component: TypesensePage,
});

function TypesensePage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Typesense" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Typesense configuration coming soon...
        </p>
      </div>
    </div>
  );
}
