import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/garage")({
  component: GaragePage,
});

function GaragePage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Garage")} />
      <div className="flex-1 px-2">
        <p className="text-muted-foreground">
          {t("Garage (S3-compatible storage) configuration coming soon...")}
        </p>
      </div>
    </div>
  );
}
