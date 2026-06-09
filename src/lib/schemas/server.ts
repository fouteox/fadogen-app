import { z } from "zod/v4";
import { formOptions } from "@tanstack/react-form";
import type { TunnelConfigParams } from "@/types";

// --- Cloudflare tunnel field group ---

/**
 * Shared by the custom and provider server dialogs via `withFieldGroup`. When
 * the tunnel is enabled, the account/domain/subdomain become required; `zoneName`
 * is stored alongside `zoneId` so the parent can build the tunnel params without
 * re-querying the zones.
 */
export const tunnelSchema = z
  .object({
    enabled: z.boolean(),
    cfIntegrationId: z.string(),
    zoneId: z.string(),
    zoneName: z.string(),
    sshSubdomain: z.string(),
  })
  .refine(
    (v) =>
      !v.enabled || (v.cfIntegrationId !== "" && v.zoneId !== "" && v.sshSubdomain.trim() !== ""),
    { message: "tunnelIncomplete" },
  );

export type TunnelFieldValues = z.infer<typeof tunnelSchema>;

export const tunnelDefaultValues: TunnelFieldValues = {
  enabled: false,
  cfIntegrationId: "",
  zoneId: "",
  zoneName: "",
  sshSubdomain: "ssh",
};

/** Builds the mutation tunnel params from the group's values, or null when off/incomplete. */
export function tunnelFromValues(v: TunnelFieldValues): TunnelConfigParams | null {
  if (!v.enabled || !v.zoneId || !v.zoneName || v.sshSubdomain.trim() === "") return null;
  return {
    integrationId: v.cfIntegrationId,
    zoneId: v.zoneId,
    zoneName: v.zoneName,
    sshSubdomain: v.sshSubdomain.trim(),
  };
}

// --- Custom (SSH) server ---

export const customServerSchema = z
  .object({
    name: z.string().min(1, "required"),
    ip: z.string().min(1, "required"),
    username: z.string(),
    port: z.string(),
    authMethod: z.enum(["agent", "password"]),
    agentKey: z.string(),
    password: z.string(),
    sudoPassword: z.string(),
    tunnel: tunnelSchema,
  })
  // SSH-agent auth needs a selected key; password auth leaves it empty.
  .refine((v) => v.authMethod !== "agent" || v.agentKey !== "", {
    message: "required",
    path: ["agentKey"],
  });

export type CustomServerFormValues = z.infer<typeof customServerSchema>;

// Annotated (not `satisfies`) so `authMethod` widens to the enum union instead
// of the "agent" literal.
const customServerDefaults: CustomServerFormValues = {
  name: "",
  ip: "",
  username: "root",
  port: "22",
  authMethod: "agent",
  agentKey: "",
  password: "",
  sudoPassword: "",
  tunnel: tunnelDefaultValues,
};

export const customServerFormOpts = formOptions({ defaultValues: customServerDefaults });

// --- Provider (cloud) server ---

export const providerServerSchema = z.object({
  name: z.string().min(1, "required"),
  integrationId: z.string().min(1, "required"),
  regionSlug: z.string().min(1, "required"),
  sizeSlug: z.string().min(1, "required"),
  tunnel: tunnelSchema,
});

export type ProviderServerFormValues = z.infer<typeof providerServerSchema>;

export const providerServerFormOpts = formOptions({
  defaultValues: {
    name: "",
    integrationId: "",
    regionSlug: "",
    sizeSlug: "",
    tunnel: tunnelDefaultValues,
  } satisfies ProviderServerFormValues,
});
