import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { LanguageSelector } from "@/components/profile/language-selector";
import { ProfileNameCard } from "@/components/profile/profile-name-card";
import { AppBehaviorCard } from "@/components/profile/app-behavior-card";
import { AcmeEmailCard } from "@/components/profile/acme-email-card";
import { GitHubCard } from "@/components/profile/github-card";
import { AppUpdateCard } from "@/components/profile/app-update-card";
import { UserBlobExportCard } from "@/components/profile/user-blob-export-card";
import { settingsQueries } from "@/lib/queries/settings";

export const Route = createFileRoute("/settings")({
  loader: ({ context: { queryClient } }) =>
    queryClient.query({ ...settingsQueries.get(), staleTime: "static" }),
  component: SettingsPage,
});

function SettingsPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Settings")} />
      <div className="min-h-0 flex-1 overflow-y-auto p-5">
        <div className="settings-sections mx-auto max-w-3xl">
          <ProfileNameCard />
          <AppBehaviorCard />
          <LanguageSelector />
          <AppUpdateCard />
          <AcmeEmailCard />
          <GitHubCard />
          <UserBlobExportCard />
        </div>
      </div>
    </div>
  );
}
