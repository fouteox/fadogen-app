import type { IntegrationType, IntegrationCapability, ProviderInfo } from "@/types";

export type { AuthMethod, ProviderInfo } from "@/types";

export const CAPABILITY_COLORS: Record<IntegrationCapability, string> = {
  dns: "bg-info/15 text-info",
  vps_provider: "bg-success/15 text-success",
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

/**
 * Dashboard page where each provider's API credentials are revoked/recreated.
 * Used by the credential-rotation guide to send the admin straight to the right
 * place. Hetzner deep-links require a project id, so they fall back to the
 * console root.
 */
export const PROVIDER_TOKEN_URLS: Record<IntegrationType, string> = {
  cloudflare: "https://dash.cloudflare.com/?to=/:account/api-tokens",
  digital_ocean: "https://cloud.digitalocean.com/account/api/tokens",
  hetzner: "https://console.hetzner.cloud/",
  hetzner_dns: "https://dns.hetzner.com/",
  vultr: "https://my.vultr.com/settings/#settingsapi",
  linode: "https://cloud.linode.com/profile/tokens",
  bunny: "https://dash.bunny.net/account/api-key",
  scaleway: "https://console.scaleway.com/iam/api-keys",
};
