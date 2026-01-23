import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/caddy")({
  component: CaddyPage,
});

function CaddyPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Caddy")} />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          {t("Caddy web server configuration coming soon...")}
        </p>
      </div>
    </div>
  );
}
