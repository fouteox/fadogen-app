import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";
import { LanguageSelector } from "@/components/profile/language-selector";
import { PublicKeyDisplay } from "@/components/profile/public-key-display";
import { SyncStatusCard } from "@/components/profile/sync-status-card";
import { AppBehaviorCard } from "@/components/profile/app-behavior-card";
import { AppUpdateCard } from "@/components/profile/app-update-card";
import { UserBlobExportCard } from "@/components/profile/user-blob-export-card";

export const Route = createFileRoute("/settings")({
  component: SettingsPage,
});

function SettingsPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Settings")} />
      <div className="flex-1 space-y-4 overflow-auto px-2">
        <AppBehaviorCard />
        <LanguageSelector />
        <PublicKeyDisplay />
        <SyncStatusCard />
        <UserBlobExportCard />
        <AppUpdateCard />
      </div>
    </div>
  );
}
