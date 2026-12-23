import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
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
  sshdPort: 22,
  password: null,
  sudoPassword: null,
  initialPrivateKey: null,
  initialAgentPublicKey: null,
  hostAccess: "admin",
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
  rotatedGeneration: 0,
  rotationInProgress: false,
  rotationError: null,
  previousInitialPublic: null,
  previousManagedPublic: null,
  previousAdminPublic: null,
  rotation: null,
  createdAt: "2026-09-26T00:00:00Z",
};

afterEach(() => {
  cleanup();
  clearMocks();
});

async function renderCard(card: Server) {
  mockCommands();
  const client = testQueryClient();
  client.setQueryData(integrationQueries.providers().queryKey, []);
  await renderWithProviders(<ServerInfoCard server={card} />, { client });
}

describe("ServerInfoCard", () => {
  test("shows each DNS-01 credential with its provider and zone", async () => {
    await renderCard(server);

    expect(screen.getByText("cloudflare · example.com")).toBeDefined();
    expect(screen.getByText("cloudflare · example.org")).toBeDefined();
  });

  test("shows them on a server whose tunnel carries SSH, its exposed sites taking DNS-01", async () => {
    await renderCard({
      ...server,
      tunnel: {
        integrationId: "int",
        zoneId: "z",
        zoneName: "example.net",
        sshSubdomain: "ssh",
        tunnelId: "t",
        tunnelToken: null,
        dnsRecordId: null,
        previousTunnelId: null,
        previousTunnelToken: null,
      },
    });

    expect(screen.getByText("cloudflare · example.com")).toBeDefined();
  });
});
