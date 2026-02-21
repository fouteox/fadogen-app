import type { IntegrationType, IntegrationCapability } from "@/types";

export type AuthMethod = "bearer_token" | "email_and_api_key" | "api_key" | "access_key_and_secret";

export interface ProviderInfo {
  type: IntegrationType;
  displayName: string;
  capabilities: { key: IntegrationCapability; label: string }[];
  authMethod: AuthMethod;
}

export const PROVIDERS: ProviderInfo[] = [
  {
    type: "bunny",
    displayName: "Bunny",
    capabilities: [{ key: "dns", label: "DNS" }],
    authMethod: "api_key",
  },
  {
    type: "cloudflare",
    displayName: "Cloudflare",
    capabilities: [
      { key: "dns", label: "DNS" },
      { key: "tunnel", label: "Tunnel" },
      { key: "backup", label: "Backup" },
    ],
    authMethod: "email_and_api_key",
  },
  {
    type: "digital_ocean",
    displayName: "DigitalOcean",
    capabilities: [
      { key: "dns", label: "DNS" },
      { key: "vps_provider", label: "VPS" },
    ],
    authMethod: "bearer_token",
  },
  {
    type: "hetzner",
    displayName: "Hetzner Cloud",
    capabilities: [{ key: "vps_provider", label: "VPS" }],
    authMethod: "bearer_token",
  },
  {
    type: "hetzner_dns",
    displayName: "Hetzner DNS",
    capabilities: [{ key: "dns", label: "DNS" }],
    authMethod: "bearer_token",
  },
  {
    type: "linode",
    displayName: "Linode",
    capabilities: [
      { key: "dns", label: "DNS" },
      { key: "vps_provider", label: "VPS" },
    ],
    authMethod: "bearer_token",
  },
  {
    type: "scaleway",
    displayName: "Scaleway",
    capabilities: [{ key: "backup", label: "Backup" }],
    authMethod: "access_key_and_secret",
  },
  {
    type: "vultr",
    displayName: "Vultr",
    capabilities: [
      { key: "dns", label: "DNS" },
      { key: "vps_provider", label: "VPS" },
    ],
    authMethod: "bearer_token",
  },
];

export const CAPABILITY_COLORS: Record<IntegrationCapability, string> = {
  dns: "bg-blue-500/15 text-blue-600 dark:text-blue-400",
  vps_provider: "bg-green-500/15 text-green-600 dark:text-green-400",
  tunnel: "bg-purple-500/15 text-purple-600 dark:text-purple-400",
  backup: "bg-cyan-500/15 text-cyan-600 dark:text-cyan-400",
};

export const VPS_PROVIDER_TYPES = PROVIDERS.filter((p) =>
  p.capabilities.some((c) => c.key === "vps_provider"),
).map((p) => p.type);

export function getProviderInfo(type: IntegrationType): ProviderInfo {
  const provider = PROVIDERS.find((p) => p.type === type);
  if (!provider) throw new Error(`Unknown provider: ${type}`);
  return provider;
}

export function getProviderDisplayName(providerType: string): string {
  return PROVIDERS.find((p) => p.type === providerType)?.displayName ?? providerType;
}

export function isVpsIntegration(integration: { provider: string }): boolean {
  return VPS_PROVIDER_TYPES.includes(integration.provider as (typeof VPS_PROVIDER_TYPES)[number]);
}
