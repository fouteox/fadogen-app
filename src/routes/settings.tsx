import { createFileRoute } from "@tanstack/react-router";
import { Toolbar } from "@/components/Toolbar";
import { PublicKeyDisplay } from "@/components/profile/public-key-display";
import { SyncStatusCard } from "@/components/profile/sync-status-card";
import { UserBlobExportCard } from "@/components/profile/user-blob-export-card";

export const Route = createFileRoute("/settings")({
  component: SettingsPage,
});

function SettingsPage() {
  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title="Settings" />
      <div className="flex-1 space-y-4 overflow-auto p-4">
        <PublicKeyDisplay />
        <SyncStatusCard />
        <UserBlobExportCard />
      </div>
    </div>
  );
}
