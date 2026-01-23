import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/servers")({
  component: ServersPage,
});

function ServersPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Servers")} />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          {t("Server management coming soon...")}
        </p>
      </div>
    </div>
  );
}
