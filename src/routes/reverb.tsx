import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Toolbar } from "@/components/Toolbar";

export const Route = createFileRoute("/reverb")({
  component: ReverbPage,
});

function ReverbPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Reverb")} />
      <div className="flex-1 px-2">
        <p className="text-muted-foreground">
          {t("Reverb configuration coming soon...")}
        </p>
      </div>
    </div>
  );
}
