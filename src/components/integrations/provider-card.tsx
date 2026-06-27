import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { Card, CardHeader, CardTitle, CardDescription, CardFooter } from "@/components/ui/card";
import { ProviderIcon } from "@/components/integrations/provider-icon";
import { CAPABILITY_COLORS, CAPABILITY_LABELS } from "@/lib/integrations";
import type { ProviderInfo } from "@/lib/integrations";
import { useProviderCapabilities } from "@/hooks/queries/use-integrations";
import type { Integration } from "@/types";

interface ProviderCardProps {
  provider: ProviderInfo;
  integration: Integration | null;
  onClick?: () => void;
}

export function ProviderCard({ provider, integration, onClick }: ProviderCardProps) {
  const { t } = useTranslation();
  const isConnected = !!integration;
  const { data: capabilities = [] } = useProviderCapabilities(provider.type);

  return (
    <Card
      className={cn("p-4 transition-colors", onClick && "cursor-pointer hover:bg-accent/50")}
      onClick={onClick}
    >
      <CardHeader className="flex flex-row items-center gap-3 p-0">
        <ProviderIcon type={provider.type} className="size-8 shrink-0" />
        <div className="flex flex-col gap-0.5">
          <CardTitle className="text-sm">{provider.displayName}</CardTitle>
          <CardDescription className={isConnected ? "text-success" : ""}>
            {isConnected ? t("Connected") : t("Not configured")}
          </CardDescription>
        </div>
      </CardHeader>
      <CardFooter className="flex-wrap gap-1 p-0">
        {capabilities.map((cap) => (
          <span
            key={cap}
            className={`rounded-full px-2 py-0.5 text-[11px] font-medium ${CAPABILITY_COLORS[cap]}`}
          >
            {CAPABILITY_LABELS[cap]}
          </span>
        ))}
      </CardFooter>
    </Card>
  );
}
