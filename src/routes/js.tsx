import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/js")({
  component: JsPage,
});

function JsPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Node.js & Bun")} />
      <div className="flex-1 px-2">
        <p className="text-muted-foreground">
          {t("Node.js and Bun version management coming soon...")}
        </p>
      </div>
    </div>
  );
}
