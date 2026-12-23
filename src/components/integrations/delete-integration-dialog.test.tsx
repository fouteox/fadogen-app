import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { serverKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { Server } from "@/types";
import { DeleteIntegrationDialog } from "./delete-integration-dialog";

afterEach(() => clearMocks());

const server: Server = {
  id: "srv",
  name: "Atlas staging",
  provider: null,
  ip: "203.0.113.1",
  status: "ready",
  providerServerId: null,
  integrationId: "cloud",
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

async function openConfirmation(servers: Server[], language = "en") {
  const client = testQueryClient();
  client.setQueryData(serverKeys.forIntegration("cloud"), servers);
  const closed: boolean[] = [];
  await renderWithProviders(
    <DeleteIntegrationDialog
      open
      onOpenChange={(open) => closed.push(open)}
      integrationId="cloud"
      integrationName="Studio"
      onSuccess={() => {}}
    />,
    { client, language },
  );
  return { client, closed };
}

test("a failed refresh blocks deletion even when an empty list had been cached", async () => {
  let failed = true;
  const { calls } = mockCommands({
    getServersForIntegration: () => {
      if (failed) throw new Error("Offline");
      return [server];
    },
  });
  const { client } = await openConfirmation([], "fr");
  await act(async () => {
    await client.invalidateQueries({ queryKey: serverKeys.forIntegration("cloud") });
  });
  expect((await screen.findByRole("alert")).textContent).toBe("Offline");
  expect(screen.queryByRole("button", { name: "Supprimer" }) === null).toBe(true);
  failed = false;
  fireEvent.click(screen.getByRole("button", { name: "Réessayer" }));
  expect(await screen.findByText(server.name)).toBeTruthy();
  expect(calls).toEqual([
    { command: "getServersForIntegration", args: { integrationId: "cloud" } },
    { command: "getServersForIntegration", args: { integrationId: "cloud" } },
  ]);
});

test.each([
  ["Delete integration, keep servers", "detach"],
  ["Delete integration and servers", "delete"],
  ["Delete", "none"],
])("only sends the chosen strategy for %s", async (label, strategy) => {
  const pending = Promise.withResolvers<null>();
  const { calls } = mockCommands({
    deleteIntegration: () => pending.promise,
    getServersForIntegration: () => [],
  });
  const { closed } = await openConfirmation(strategy === "none" ? [] : [server]);
  const cancel = screen.getByRole("button", { name: "Cancel" });
  await waitFor(() => expect(document.activeElement === cancel).toBe(true));
  fireEvent.click(screen.getByRole("button", { name: label }));
  await waitFor(() => expect(cancel.hasAttribute("disabled")).toBe(true));
  fireEvent.keyDown(cancel, { key: "Escape" });
  expect(closed).toEqual([]);
  expect(calls).toEqual([
    { command: "deleteIntegration", args: { integrationId: "cloud", serverStrategy: strategy } },
  ]);
  await act(async () => pending.resolve(null));
  await waitFor(() => expect(closed).toEqual([false]));
});

test("offers no deletion while a server is reached through a tunnel of the integration", async () => {
  mockCommands({});
  await openConfirmation([
    {
      ...server,
      integrationId: null,
      tunnel: {
        integrationId: "cloud",
        zoneId: "zone",
        zoneName: "example.com",
        sshSubdomain: "ssh",
        tunnelId: null,
        tunnelToken: null,
        dnsRecordId: null,
        previousTunnelId: null,
        previousTunnelToken: null,
      },
    },
  ]);
  expect(screen.getByText(server.name)).toBeTruthy();
  expect(
    screen.getByText(
      "The Studio integration manages the tunnel these servers are reached through. Delete them first.",
    ),
  ).toBeTruthy();
  expect(screen.getAllByRole("button").map((button) => button.textContent)).toEqual(["Cancel"]);
});
