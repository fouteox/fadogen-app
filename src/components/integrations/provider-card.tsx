import { useTranslation } from "react-i18next";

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
    <Card className="relative min-w-0 gap-3 p-4 shadow-none transition-colors has-[button:hover]:bg-accent/50">
      {onClick && (
        <button
          type="button"
          className="absolute inset-0 cursor-pointer rounded-xl focus-visible:outline-2"
          onClick={onClick}
          aria-label={t("Open {{name}}", { name: provider.displayName })}
        />
      )}
      <CardHeader className="flex flex-row items-center gap-3 p-0">
        <ProviderIcon type={provider.type} className="size-8 shrink-0" />
        <div className="flex min-w-0 flex-col gap-0.5 [overflow-wrap:anywhere]">
          <CardTitle className="text-sm">{provider.displayName}</CardTitle>
          <CardDescription className={isConnected ? "text-success" : ""}>
            {isConnected ? t("Connected") : t("Not configured")}
          </CardDescription>
        </div>
      </CardHeader>
      {capabilities.length > 0 && (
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
      )}
    </Card>
  );
}
