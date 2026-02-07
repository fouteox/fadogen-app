// TODO: Implement integration list and management
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Plug } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";

export const Route = createFileRoute("/integrations")({
  component: IntegrationsPage,
});

function IntegrationsPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Integrations")} />
      <Empty className="flex-1">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Plug />
          </EmptyMedia>
          <EmptyTitle>{t("No integrations")}</EmptyTitle>
          <EmptyDescription>
            {t("Integration management is not yet available.")}
          </EmptyDescription>
        </EmptyHeader>
      </Empty>
    </div>
  );
}
