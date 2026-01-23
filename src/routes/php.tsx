import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/php")({
  component: PhpPage,
});

function PhpPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="PHP" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          PHP version management coming soon...
        </p>
      </div>
    </div>
  );
}
