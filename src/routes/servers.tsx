// TODO: Implement server list and management
import { createFileRoute } from "@tanstack/react-router";
import { useTranslation } from "react-i18next";
import { Server } from "lucide-react";
import { Toolbar } from "@/components/Toolbar";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";

export const Route = createFileRoute("/servers")({
  component: ServersPage,
});

function ServersPage() {
  const { t } = useTranslation();

  return (
    <div className="flex flex-1 flex-col">
      <Toolbar title={t("Servers")} />
      <Empty className="flex-1">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Server />
          </EmptyMedia>
          <EmptyTitle>{t("No servers")}</EmptyTitle>
          <EmptyDescription>
            {t("Server management is not yet available.")}
          </EmptyDescription>
        </EmptyHeader>
      </Empty>
    </div>
  );
}
