import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, screen } from "@testing-library/react";
import { ServerInfoCard } from "@/components/servers/server-info-card";
import { integrationQueries } from "@/lib/queries/integrations";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { Server } from "@/types";

const server: Server = {
  id: "srv",
  name: "srv",
  provider: null,
  ip: "203.0.113.1",
  status: "ready",
  providerServerId: null,
  integrationId: null,
  provisioningIntegrationId: null,
  providerSshKeyId: null,
  username: null,
  port: 22,
  password: null,
  sudoPassword: null,
  initialPrivateKey: null,
  initialAgentPublicKey: null,
  managedUsername: "deploy",
  managedPrivateKey: null,
  managedPublicKey: null,
  adminPrivateKey: null,
  adminPublicKey: null,
  tunnel: null,
  dnsProviders: [
    { provider: "cloudflare", zone: "example.com" },
    { provider: "cloudflare", zone: "example.org" },
  ],
  createdAt: "2026-09-26T00:00:00Z",
};

afterEach(cleanup);

describe("ServerInfoCard", () => {
  test("shows each DNS-01 credential with its provider and zone", async () => {
    const client = testQueryClient();
    client.setQueryData(integrationQueries.providers().queryKey, []);
    await renderWithProviders(<ServerInfoCard server={server} />, { client });

    expect(screen.getByText("cloudflare · example.com")).toBeDefined();
    expect(screen.getByText("cloudflare · example.org")).toBeDefined();
  });
});
