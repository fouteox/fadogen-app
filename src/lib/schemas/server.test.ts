import { describe, expect, test } from "bun:test";
import { tunnelFromValues, tunnelSchema, type TunnelFieldValues } from "./server";

function values(over: Partial<TunnelFieldValues>): TunnelFieldValues {
  return {
    enabled: true,
    cfIntegrationId: "cf-1",
    zoneId: "zone-1",
    zoneName: "example.com",
    sshSubdomain: "ssh",
    ...over,
  };
}

describe("tunnel form validity and param builder agree", () => {
  // The form's validity (schema refine) and the mutation param builder
  // (tunnelFromValues) must check the SAME notion of "complete": an enabled
  // tunnel that validates must produce params, and one that doesn't must be null.
  // Otherwise a form can validate yet silently create a server with no tunnel.
  const cases: Array<[string, TunnelFieldValues]> = [
    ["complete", values({})],
    ["disabled", values({ enabled: false })],
    ["missing account", values({ cfIntegrationId: "" })],
    ["missing zoneId", values({ zoneId: "" })],
    ["missing zoneName", values({ zoneName: "" })],
    ["blank subdomain", values({ sshSubdomain: "  " })],
  ];

  for (const [label, v] of cases) {
    test(label, () => {
      const validAndEnabled = tunnelSchema.safeParse(v).success && v.enabled;
      expect(tunnelFromValues(v) !== null).toBe(validAndEnabled);
    });
  }
});
