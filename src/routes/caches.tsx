import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/caches")({
  component: CachesPage,
});

function CachesPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Caches")} />
      <div className="flex-1 px-2">
        <p className="text-muted-foreground">
          {t("Cache management coming soon...")}
        </p>
      </div>
    </div>
  );
}
