import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/toolbar";
import { LanguageSelector } from "@/components/profile/language-selector";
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
      <div className="flex-1 space-y-4 overflow-auto px-2">
        <AppBehaviorCard />
        <AcmeEmailCard />
        <GitHubCard />
        <LanguageSelector />
        <UserBlobExportCard />
        <AppUpdateCard />
      </div>
    </div>
  );
}
