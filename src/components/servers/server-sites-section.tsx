import { useTranslation } from "react-i18next";
import { Globe } from "lucide-react";
import { Card, CardTitle, CardDescription } from "@/components/ui/card";
import {
  Empty,
  EmptyHeader,
  EmptyMedia,
  EmptyTitle,
  EmptyDescription,
} from "@/components/ui/empty";

/**
 * Sites attached to a server. A placeholder until site deployment lands — it
 * reserves the layout slot so the overview is laid out for the final feature.
 */
export function ServerSitesSection() {
  const { t } = useTranslation();

  return (
    <Card className="gap-3 p-4">
      <div className="flex flex-col gap-1">
        <CardTitle className="text-sm">{t("Sites")}</CardTitle>
        <CardDescription className="text-xs">
          {t("Applications deployed to this server.")}
        </CardDescription>
      </div>
      <Empty className="border border-dashed">
        <EmptyHeader>
          <EmptyMedia variant="icon">
            <Globe />
          </EmptyMedia>
          <EmptyTitle>{t("No sites yet")}</EmptyTitle>
          <EmptyDescription>{t("Deploying sites to servers is coming soon.")}</EmptyDescription>
        </EmptyHeader>
      </Empty>
    </Card>
  );
}
