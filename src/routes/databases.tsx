import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/databases")({
  component: DatabasesPage,
});

function DatabasesPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Databases")} />
      <div className="flex-1 px-2">
        <p className="text-muted-foreground">
          {t("Database management coming soon...")}
        </p>
      </div>
    </div>
  );
}
