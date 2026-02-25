import type { IntegrationType, IntegrationCapability, ProviderInfo } from "@/types";

export type { AuthMethod, ProviderInfo } from "@/types";

export const CAPABILITY_COLORS: Record<IntegrationCapability, string> = {
  dns: "bg-blue-500/15 text-blue-600 dark:text-blue-400",
  vps_provider: "bg-green-500/15 text-green-600 dark:text-green-400",
  tunnel: "bg-purple-500/15 text-purple-600 dark:text-purple-400",
  backup: "bg-cyan-500/15 text-cyan-600 dark:text-cyan-400",
};

export const CAPABILITY_LABELS: Record<IntegrationCapability, string> = {
  dns: "DNS",
  vps_provider: "VPS",
  tunnel: "Tunnel",
  backup: "Backup",
};

export function getProviderDisplayName(providers: ProviderInfo[], type: IntegrationType): string {
  return providers.find((p) => p.type === type)?.displayName ?? type;
}
