import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import {
  createMemoryHistory,
  createRootRoute,
  createRouter,
  RouterContextProvider,
} from "@tanstack/react-router";
import { mockCommands, type SshAgentIdentity } from "@/bindings";
import { integrationKeys, serverKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { CustomServerDialog } from "./custom-server-dialog";
afterEach(() => clearMocks());
test("an SSH lookup failure can be retried and a missing identity cannot be submitted", async () => {
  const client = testQueryClient();
  client.setQueryData(integrationKeys.list(), []);
  client.setQueryData(integrationKeys.providers(), []);
  const identity: SshAgentIdentity = {
    comment: "Work",
    publicKey: "demo",
    fingerprint: "demo-fingerprint",
  };
  const backend = mockCommands({
    listSshAgentIdentities: () => {
      if (backend.calls.length === 1) throw new Error("offline");
      return [identity];
    },
  });
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  await renderWithProviders(
    <RouterContextProvider router={router}>
      <CustomServerDialog open onOpenChange={() => {}} />
    </RouterContextProvider>,
    { client },
  );
  expect((await screen.findByRole("alert")).textContent).toBe("Could not load options.");
  fireEvent.click(screen.getByRole("button", { name: "Retry Agent key" }));
  await screen.findByRole("combobox", { name: "Agent key" });
  const submit = screen.getByRole("button", { name: "Add server" });
  fireEvent.change(screen.getByLabelText("Name"), { target: { value: "sample" } });
  fireEvent.change(screen.getByLabelText("IP address"), { target: { value: "203.0.113.1" } });
  await waitFor(() => expect(submit.hasAttribute("disabled")).toBe(false));
  const port = screen.getByLabelText("Port");
  fireEvent.change(port, { target: { value: "65536" } });
  fireEvent.blur(port);
  expect((await screen.findByRole("alert")).textContent).toContain("65535");
  fireEvent.change(port, { target: { value: "22" } });
  await waitFor(() => expect(submit.hasAttribute("disabled")).toBe(false));
  await act(async () => {
    client.setQueryData(serverKeys.agentIdentities(), []);
  });
  await waitFor(() => expect(submit.hasAttribute("disabled")).toBe(true));
  fireEvent.submit(submit.closest("form")!);
  fireEvent.click(screen.getByRole("button", { name: "Password" }));
  expect(screen.getByRole("button", { name: "Password" }).getAttribute("aria-pressed")).toBe(
    "true",
  );
  expect(backend.calls.map(({ command }) => command)).toEqual([
    "listSshAgentIdentities",
    "listSshAgentIdentities",
  ]);
});
