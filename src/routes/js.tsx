import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/js")({
  component: JsPage,
});

function JsPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Node.js & Bun" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Node.js and Bun version management coming soon...
        </p>
      </div>
    </div>
  );
}
