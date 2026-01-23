import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/php")({
  component: PhpPage,
});

function PhpPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("PHP")} />
      <div className="flex-1 p-4">
        <p className="text-muted-foreground">
          {t("PHP version management coming soon...")}
        </p>
      </div>
    </div>
  );
}
