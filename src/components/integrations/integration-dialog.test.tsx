import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { chooseOption } from "@/test/select";
import { serverKeys, integrationKeys } from "@/lib/query-keys";
import { ProviderCard } from "./provider-card";
import { renderWithProviders, testQueryClient } from "@/test/render";
import type { Integration, ProviderInfo } from "@/types";
import { IntegrationDialog } from "./integration-dialog";

afterEach(() => clearMocks());

const provider: ProviderInfo = {
  type: "bunny",
  displayName: "Bunny",
  authMethod: "api_key",
  capabilities: ["dns"],
};
const integration: Integration = {
  id: "bunny-test",
  provider: provider.type,
  credentials: "{}",
  createdAt: "2026-01-01T00:00:00Z",
  rotatedGeneration: 0,
  rotation: null,
};

test("saving credentials keeps the editor open and prevents competing deletion", async () => {
  const pending = Promise.withResolvers<null>();
  const commands: string[] = [];
  mockIPC((command) => {
    commands.push(command);
    return pending.promise;
  });
  const closed: boolean[] = [];
  await renderWithProviders(
    <IntegrationDialog
      open
      provider={provider}
      integration={integration}
      onOpenChange={(v) => closed.push(v)}
    />,
  );
  const key = screen.getByLabelText("API Key") as HTMLInputElement;
  expect(key.type).toBe("password");
  expect(key.value).toBe("");
  fireEvent.change(key, { target: { value: "example-key" } });
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  const cancel = screen.getByRole("button", { name: "Cancel" });
  await waitFor(() => expect(cancel.hasAttribute("disabled")).toBe(true));
  expect(screen.getByRole("button", { name: "Delete" }).hasAttribute("disabled")).toBe(true);
  expect(key.closest("fieldset")?.disabled).toBe(true);
  fireEvent.keyDown(cancel, { key: "Escape" });
  expect(closed).toEqual([]);
  expect(commands).toEqual(["update_integration"]);
  await act(async () => pending.resolve(null));
  await waitFor(() => expect(closed).toEqual([false]));
});

test("a missing API key is described by the validation message without any call", async () => {
  const calls: string[] = [];
  mockIPC((command) => {
    calls.push(command);
    return null;
  });
  await renderWithProviders(
    <IntegrationDialog open provider={provider} integration={null} onOpenChange={() => {}} />,
    { language: "fr" },
  );
  const key = screen.getByLabelText(/API/i);
  fireEvent.submit(key.closest("form")!);
  const alert = await screen.findByRole("alert");
  expect(key.getAttribute("aria-invalid")).toBe("true");
  expect(key.getAttribute("aria-describedby")).toBe(alert.id);
  expect(alert.textContent).toBe("Ce champ est requis.");
  expect(calls).toEqual([]);
});

test("Scaleway defaults to Paris, masks both keys and submits the selected region", async () => {
  const requests: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "add_integration") {
      requests.push(args);
      throw new Error("offline");
    }
    return null;
  });
  const scaleway: ProviderInfo = {
    type: "scaleway",
    displayName: "Scaleway",
    authMethod: "access_key_and_secret",
    capabilities: ["backup"],
  };
  await renderWithProviders(
    <IntegrationDialog provider={scaleway} integration={null} open onOpenChange={() => {}} />,
  );
  const region = screen.getByRole("combobox", { name: "Region" });
  expect(region.textContent).toContain("Paris");
  for (const [name, value] of [
    ["Access Key", "sample"],
    ["Secret Key", "example"],
  ]) {
    const key = screen.getByLabelText(name) as HTMLInputElement;
    expect(key.type).toBe("password");
    expect(key.value).toBe("");
    fireEvent.change(key, { target: { value } });
  }
  for (const value of ["nl-ams", "fr-par", "pl-waw"]) {
    await chooseOption("Region", new RegExp(value));
    expect(region.textContent).toContain(value);
  }
  fireEvent.click(screen.getByRole("button", { name: "Connect" }));
  await screen.findByRole("alert");
  expect(requests).toEqual([
    {
      provider: "scaleway",
      credentials: {
        type: "access_key_and_secret",
        access_key: "sample",
        secret_key: "example",
        region: "pl-waw",
      },
    },
  ]);
});
test("Cloudflare help uses the account console and a blank token never leaves the form", async () => {
  const requests: unknown[] = [],
    links: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "plugin:opener|open_url") links.push(args);
    if (cmd === "add_integration") {
      requests.push(args);
      return integration;
    }
    return null;
  });
  let open = true;
  const cf: ProviderInfo = {
    type: "cloudflare",
    displayName: "Cloudflare",
    authMethod: "bearer_token",
    capabilities: ["dns"],
  };
  await renderWithProviders(
    <IntegrationDialog
      provider={cf}
      integration={null}
      open
      onOpenChange={(v) => {
        open = v;
      }}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Open Cloudflare dashboard" }));
  expect(links[0]).toMatchObject({ url: "https://dash.cloudflare.com/?to=/:account/api-tokens" });
  const token = screen.getByLabelText("API Token") as HTMLInputElement;
  expect(token.type).toBe("password");
  const connect = screen.getByRole("button", { name: "Connect" });
  fireEvent.change(token, { target: { value: "  " } });
  await act(async () => {
    fireEvent.click(connect);
  });
  expect(requests.length).toBe(0);
  expect(token.getAttribute("aria-invalid")).toBe("true");
  fireEvent.change(token, { target: { value: "sample" } });
  fireEvent.click(connect);
  await waitFor(() => expect(open).toBe(false));
  expect(requests).toEqual([
    { provider: "cloudflare", credentials: { type: "bearer_token", token: "sample" } },
  ]);
});
test("provider card opens the editor and cancelling deletion keeps the editor", async () => {
  const client = testQueryClient();
  client.setQueryData(serverKeys.forIntegration(integration.id), []);
  client.setQueryData(integrationKeys.providerCapabilities(provider.type), provider.capabilities);
  const calls: string[] = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    return null;
  });
  let clicks = 0;
  const { rerender } = await renderWithProviders(
    <ProviderCard provider={provider} integration={integration} onClick={() => clicks++} />,
    { client },
  );
  fireEvent.click(screen.getByRole("button", { name: "Open Bunny" }));
  expect(clicks).toBe(1);
  rerender(
    <IntegrationDialog
      open
      provider={provider}
      integration={integration}
      onOpenChange={() => {}}
    />,
  );
  fireEvent.click(screen.getByRole("button", { name: "Delete" }));
  await screen.findByText("Delete integration");
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByText("Delete integration") === null).toBe(true));
  expect(screen.getByLabelText("API Key").tagName).toBe("INPUT");
  expect(calls.includes("delete_integration")).toBe(false);
});
