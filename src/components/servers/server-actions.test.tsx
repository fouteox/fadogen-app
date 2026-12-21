import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import {
  createMemoryHistory,
  createRootRoute,
  createRouter,
  RouterContextProvider,
} from "@tanstack/react-router";
import {
  mockCommands,
  type ServerRegion,
  type ServerSize,
  type CloudflareZone,
  type SshAgentIdentity,
} from "@/bindings";
import type { AddCustomServerParams, Integration } from "@/types";
import { integrationKeys, serverKeys } from "@/lib/query-keys";
import { mockPlugins } from "@/test/plugins";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { server } from "@/test/server";
import { chooseOption } from "@/test/select";
import { CustomServerDialog } from "./custom-server-dialog";
import { ProviderServerDialog } from "./provider-server-dialog";
import { AddServerChoiceDialog } from "./add-server-choice-dialog";
import { DeleteServerDialog } from "./delete-server-dialog";
import { RenameServerDialog } from "./rename-server-dialog";

afterEach(() => clearMocks());

const button = (name: string | RegExp) => screen.getByRole("button", { name });
function fill(name: string, value: string) {
  fireEvent.change(screen.getByLabelText(name), { target: { value } });
}
const integrations: Integration[] = (["hetzner", "vultr", "cloudflare"] as const).map(
  (provider) => ({
    provider,
    id: provider + "-id",
    credentials: "",
    createdAt: server.createdAt,
    rotatedGeneration: 0,
    rotation: null,
  }),
);
const regions: ServerRegion[] = [
  { slug: "pa", displayName: "Paris" },
  { slug: "ly", displayName: "Lyon" },
];
const sizes: ServerSize[] = [
  {
    slug: "s",
    displayName: "Small",
    availableRegions: ["pa"],
    priceMonthly: 8,
    specs: { vcpus: 1, memoryMb: 2048, diskGb: 20 },
  },
];
const zones: CloudflareZone[] = [{ id: "zone", name: "example.org" }];
const keys: SshAgentIdentity[] = ["Work", "Demo"].map((comment) => ({
  comment,
  publicKey: comment + "-key",
  fingerprint: comment + "-id",
}));

function seed() {
  const client = testQueryClient();
  client.setQueryData(integrationKeys.list(), integrations);
  client.setQueryData(integrationKeys.providers(), []);
  client.setQueryData(integrationKeys.vpsProviders(), ["hetzner", "vultr"]);
  return client;
}
async function mount(client: ReturnType<typeof seed>, custom = false) {
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  let closed = false;
  const Dialog = custom ? CustomServerDialog : ProviderServerDialog;
  await renderWithProviders(
    <RouterContextProvider router={router}>
      <Dialog
        open
        onOpenChange={(open) => {
          closed = !open;
        }}
      />
    </RouterContextProvider>,
    { client },
  );
  return () => closed;
}
test("SSH works without a VPS and each choice closes the menu before handing off", async () => {
  mockCommands();
  const events: string[] = [];
  const menu = (enabled: boolean) => (
    <AddServerChoiceDialog
      open
      hasVpsIntegrations={enabled}
      onOpenChange={(open) => events.push(String(open))}
      onProvider={() => events.push("cloud")}
      onCustom={() => events.push("ssh")}
    />
  );
  const { rerender } = await renderWithProviders(menu(false));
  expect(button(/Cloud provider/).hasAttribute("disabled")).toBe(true);
  fireEvent.click(button(/Custom SSH/));
  rerender(menu(true));
  fireEvent.click(button(/Cloud provider/));
  expect(events).toEqual(["false", "ssh", "false", "cloud"]);
});
test("SSH submission keeps passwords separate from agent credentials", async () => {
  const client = seed();
  const submitted: AddCustomServerParams[] = [];
  mockCommands({
    listSshAgentIdentities: () => keys,
    addCustomServer: ({ params }) => {
      submitted.push(params);
      throw new Error("SSH offline");
    },
  });
  mockPlugins({ "plugin:log|log": () => {} });
  const closed = await mount(client, true);
  expect(screen.getByText("Loading agent keys...").textContent).toBeTruthy();
  await screen.findByRole("combobox", { name: "Agent key" });
  fill("Name", " local ");
  fill("IP address", server.ip!);
  fill("Username", " demo ");
  fireEvent.click(button("Password"));
  fill("Password", "sample");
  fill("Sudo password", "fake");
  fireEvent.click(button("Add server"));
  await screen.findByRole("alert");
  expect(submitted[0]).toMatchObject({
    name: "local",
    username: "demo",
    sudoPassword: "fake",
    password: "sample",
  });
  fireEvent.click(button("SSH agent"));
  await chooseOption("Agent key", /Demo/);
  fireEvent.click(button("Add server"));
  await waitFor(() => expect(submitted.length).toBe(2));
  expect(submitted[1]).toMatchObject({ agentPublicKey: "Demo-key", sudoPassword: "fake" });
  expect(JSON.stringify(submitted[1])).not.toContain("sample");
  await screen.findByRole("alert");
  fireEvent.click(button("Cancel"));
  expect(closed()).toBe(true);
});
test("a region change filters plans and a provider change resets both selections", async () => {
  const client = seed();
  for (const id of ["hetzner-id", "vultr-id"]) {
    client.setQueryData(serverKeys.regions(id), regions);
    client.setQueryData(serverKeys.sizes(id), sizes);
  }
  client.setQueryData(serverKeys.cloudflareZones("cloudflare-id"), zones);
  const { calls } = mockCommands({
    addProviderServer: () => {
      throw new Error("offline");
    },
  });
  mockPlugins({ "plugin:log|log": () => {} });
  const closed = await mount(client);
  fill("Server name", " demo ");
  await chooseOption("Provider", /hetzner/);
  await chooseOption("Region", /Paris/);
  await chooseOption("Size", /Small/);
  await chooseOption("Region", /Lyon/);
  await screen.findByText("No sizes available for this selection.");
  await waitFor(() => expect(button("Create server").hasAttribute("disabled")).toBe(true));
  await chooseOption("Provider", /vultr/);
  expect(screen.getByLabelText("Region").textContent).not.toContain("Lyon");
  await chooseOption("Region", /Paris/);
  await chooseOption("Size", /Small/);
  fireEvent.click(screen.getByRole("switch", { name: "Cloudflare tunnel" }));
  await chooseOption("Cloudflare account", /cloudflare/);
  await chooseOption("Domain", /example.org/);
  fill("SSH subdomain", " dev ");
  await screen.findByText("dev.example.org");
  fireEvent.click(button("Create server"));
  await screen.findByRole("alert");
  expect(calls).toEqual([
    {
      command: "addProviderServer",
      args: {
        params: {
          name: "demo",
          regionSlug: "pa",
          sizeSlug: "s",
          integrationId: "vultr-id",
          tunnel: {
            integrationId: "cloudflare-id",
            zoneId: "zone",
            zoneName: "example.org",
            sshSubdomain: "dev",
          },
        },
      },
    },
  ]);
  await act(async () => {
    client.setQueryData(serverKeys.cloudflareZones("cloudflare-id"), []);
  });
  await screen.findByText("No domains available.");
  await waitFor(() => expect(button("Create server").hasAttribute("disabled")).toBe(true));
  fireEvent.click(screen.getByRole("switch", { name: "Cloudflare tunnel" }));
  await act(async () => {
    client.setQueryData(serverKeys.sizes("vultr-id"), []);
  });
  await screen.findByText("No sizes available for this selection.");
  await waitFor(() => expect(button("Create server").hasAttribute("disabled")).toBe(true));
  fireEvent.submit(button("Create server").closest("form")!);
  fireEvent.click(button("Cancel"));
  expect(closed()).toBe(true);
  expect(calls.length).toBe(1);
});
test("loading, failed and empty catalogues keep server creation unavailable", async () => {
  const client = seed();
  client.setQueryData(integrationKeys.list(), [integrations[0], integrations[2]]);
  const response = Promise.withResolvers<never>();
  let offline = true;
  const catalogue = () => (offline ? response.promise : []);
  mockCommands({
    listServerRegions: catalogue,
    listServerSizes: catalogue,
    listCloudflareZones: catalogue,
  });
  await mount(client);
  fireEvent.click(screen.getByRole("switch", { name: "Cloudflare tunnel" }));
  for (const label of ["regions", "sizes", "domains"])
    await screen.findByText("Loading " + label + "...");
  response.reject(new Error("offline"));
  await waitFor(() => expect(screen.queryAllByRole("alert").length).toBe(3));
  expect(button("Create server").hasAttribute("disabled")).toBe(true);
  offline = false;
  for (const label of ["Region", "Size", "Domain"]) fireEvent.click(button("Retry " + label));
  await screen.findByText("No regions available.");
  await screen.findByText("No sizes available for this selection.");
  await screen.findByText("No domains available.");
  expect(button("Create server").hasAttribute("disabled")).toBe(true);
  await act(async () => {
    client.setQueryData(integrationKeys.list(), []);
  });
  await screen.findByText("Add a Cloudflare integration to enable tunnel access.");
  const toggle = screen.getByRole("switch", { name: "Cloudflare tunnel" });
  fireEvent.click(toggle);
  expect(toggle.getAttribute("aria-checked")).toBe("false");
});
test("rename rejects an unchanged or blank name and allows cancellation after an error", async () => {
  const { calls } = mockCommands({
    renameServer: () => {
      throw new Error("offline");
    },
  });
  let open = true;
  await renderWithProviders(
    <RenameServerDialog
      server={server}
      open
      onOpenChange={(v) => {
        open = v;
      }}
    />,
  );
  expect(button("Save").hasAttribute("disabled")).toBe(true);
  fill("Server name", " ");
  expect(button("Save").hasAttribute("disabled")).toBe(true);
  fill("Server name", " edited ");
  fireEvent.click(button("Save"));
  await screen.findByRole("alert");
  expect(calls).toEqual([
    { command: "renameServer", args: { serverId: server.id, name: "edited" } },
  ]);
  expect(open).toBe(true);
  fireEvent.click(button("Cancel"));
  expect(open).toBe(false);
});
test("managed deletion warns, locks the dialog while pending and can be retried after refusal", async () => {
  let attempts = 0;
  const response = Promise.withResolvers<never>();
  const { calls } = mockCommands({
    deleteServer: () => (++attempts === 1 ? response.promise : null),
  });
  let open = true,
    done = 0;
  const client = testQueryClient();
  client.setQueryData(serverKeys.list(), [server]);
  await renderWithProviders(
    <DeleteServerDialog
      server={{ ...server, provider: "hetzner", providerServerId: "demo" }}
      open
      onOpenChange={(v) => {
        open = v;
      }}
      onSuccess={() => done++}
    />,
    { client },
  );
  await screen.findByText(/will also be deleted there/);
  fireEvent.click(button("Delete"));
  await waitFor(() => expect(button("Cancel").hasAttribute("disabled")).toBe(true));
  fireEvent.click(button("Cancel"));
  expect(open).toBe(true);
  response.reject(new Error("offline"));
  await screen.findByRole("alert");
  expect(done).toBe(0);
  expect(client.getQueryData(serverKeys.list())).toEqual([server]);
  fireEvent.click(button("Delete"));
  await waitFor(() => expect(done).toBe(1));
  expect(calls).toEqual([
    { command: "deleteServer", args: { serverId: server.id } },
    { command: "deleteServer", args: { serverId: server.id } },
  ]);
  expect(open).toBe(false);
  expect(client.getQueryData(serverKeys.list())).toEqual([]);
});
