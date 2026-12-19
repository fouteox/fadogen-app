import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { ProviderInfo } from "@/bindings";
import type { Integration, Team } from "@/types";
import { renderWithProviders } from "@/test/render";
import { server } from "@/test/server";
import { team } from "@/test/team";
import { CredentialRotationNotice } from "./credential-rotation-notice";
afterEach(() => clearMocks());

const destinations = {
  cloudflare: "https://dash.cloudflare.com/?to=/:account/api-tokens",
  digital_ocean: "https://cloud.digitalocean.com/account/api/tokens",
  hetzner: "https://console.hetzner.cloud/",
  hetzner_dns: "https://dns.hetzner.com/",
  vultr: "https://my.vultr.com/settings/#settingsapi",
  linode: "https://cloud.linode.com/profile/tokens",
  bunny: "https://dash.bunny.net/account/api-key",
  scaleway: "https://console.scaleway.com/iam/api-keys",
};
const button = (name: string) => screen.getByRole("button", { name });
test("each named dashboard goes to its own provider and rotation opens the requested editor", async () => {
  const opened: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "plugin:opener|open_url") opened.push(args);
    return null;
  });
  const integrations: Integration[] = Object.keys(destinations).map((key) => ({
    id: key,
    provider: key as Integration["provider"],
    createdAt: team.createdAt,
    credentials: "",
    rotatedGeneration: 0,
    rotation: null,
  }));
  const provider: ProviderInfo = {
    type: "bunny",
    displayName: "Bunny",
    authMethod: "api_key",
    capabilities: ["dns"],
  };
  await renderWithProviders(
    <CredentialRotationNotice
      team={{ ...team, rotationRequired: true, integrations }}
      providers={[provider]}
    />,
  );
  for (const [key, url] of Object.entries(destinations)) {
    fireEvent.click(button("Dashboard " + (key === "bunny" ? "Bunny" : key)));
    expect(opened.at(-1)).toMatchObject({ url });
  }
  expect(opened.length).toBe(8);
  fireEvent.click(button("Rotate token Bunny"));
  await screen.findByText("Edit Bunny");
  fireEvent.click(button("Cancel"));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
});
test("failed server rotation blocks acknowledgement, both failures remain dismissible", async () => {
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "acknowledge_credential_rotation" || cmd === "retry_server_rotation") {
      calls.push(args);
      throw new Error("offline");
    }
    return null;
  });
  const renderNotice = (rotation: "failed" | "done") => {
    const data: Team = { ...team, rotationRequired: true, servers: [{ ...server, rotation }] };
    return <CredentialRotationNotice team={data} providers={[]} />;
  };
  const { rerender } = await renderWithProviders(renderNotice("failed"));
  expect(button("Mark rotation complete").hasAttribute("disabled")).toBe(true);
  fireEvent.click(button("Retry"));
  await screen.findByText("offline");
  fireEvent.click(button("Close"));
  await waitFor(() => expect(screen.queryByText("offline") === null).toBe(true));
  rerender(renderNotice("done"));
  fireEvent.click(button("Mark rotation complete"));
  await screen.findByText("offline");
  fireEvent.click(button("Close"));
  expect(calls).toEqual([{ serverId: server.id }, { teamId: team.id }]);
  await waitFor(() => expect(screen.queryByText("offline") === null).toBe(true));
});
