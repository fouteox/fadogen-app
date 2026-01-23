import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/mail")({
  component: MailPage,
});

function MailPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Mail" />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          Mailpit configuration coming soon...
        </p>
      </div>
    </div>
  );
}
