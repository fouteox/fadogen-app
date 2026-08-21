import { useTranslation } from "react-i18next";
import { useProviders } from "@/hooks/queries/use-integrations";
import { getProviderDisplayName } from "@/lib/integrations";
import type { Server } from "@/types";

/**
 * The human label for a server's origin: its cloud provider's display name, or
 * "Custom SSH" for a manually added server. Single source of truth shared by the
 * list card, the summary line and the info card.
 */
export function useServerProviderLabel(server: Pick<Server, "provider">): string {
  const { t } = useTranslation();
  const { data: providers = [] } = useProviders();
  return server.provider === null
    ? t("Custom SSH")
    : getProviderDisplayName(providers, server.provider);
}
