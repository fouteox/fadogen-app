import type { ComponentType, SVGProps } from "react";
import {
  BunnyIcon,
  CloudflareIcon,
  DigitalOceanIcon,
  HetznerIcon,
  LinodeIcon,
  ScalewayIcon,
  VultrIcon,
} from "@/components/icons";
import type { IntegrationType } from "@/types";

const ICON_MAP: Record<IntegrationType, ComponentType<SVGProps<SVGSVGElement>>> = {
  cloudflare: CloudflareIcon,
  digital_ocean: DigitalOceanIcon,
  hetzner: HetznerIcon,
  hetzner_dns: HetznerIcon,
  vultr: VultrIcon,
  linode: LinodeIcon,
  bunny: BunnyIcon,
  scaleway: ScalewayIcon,
};

interface ProviderIconProps extends SVGProps<SVGSVGElement> {
  type: IntegrationType;
}

/** The brand logo for a cloud/DNS provider. Shared by the integrations grid and the server list. */
export function ProviderIcon({ type, ...props }: ProviderIconProps) {
  const Icon = ICON_MAP[type];
  return <Icon {...props} />;
}
