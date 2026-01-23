import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/reverb")({
  component: ReverbPage,
});

function ReverbPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Reverb" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Reverb configuration coming soon...
        </p>
      </div>
    </div>
  );
}
