import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/integrations")({
  component: IntegrationsPage,
});

function IntegrationsPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Integrations")} />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          {t("Integration management coming soon...")}
        </p>
      </div>
    </div>
  );
}
