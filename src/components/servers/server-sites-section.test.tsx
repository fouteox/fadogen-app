import { SiteSecretsBlockedNotice } from "@/components/teams/site-secrets-blocked-notice";
import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { Team } from "@/bindings";
import { ServerSitesSection } from "./server-sites-section";
import { projectKeys, teamKeys } from "@/lib/query-keys";
import { siteQuery } from "@/lib/queries/deployment";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { project } from "@/test/project";
import { server } from "@/test/server";
import { withRouter } from "@/test/router";
import { team } from "@/test/team";
import { linked, deployed } from "@/test/production";

afterEach(() => {
  cleanup();
  clearMocks();
});
async function renderSection(remote = false) {
  const actions: Array<[string, unknown]> = [];
  mockIPC((command, args) => {
    actions.push([command, args]);
    if (command === "prepare_production_proxy") throw new Error("offline");
    if (command === "list_http_sites") return [deployed];
    return null;
  });
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [linked],
  });
  client.setQueryData(projectKeys.list(), remote ? [] : [project]);
  client.setQueryData(siteQuery(team.id, server.id).queryKey, [deployed]);
  await renderWithProviders(withRouter(<ServerSitesSection server={server} />), { client });
  return { actions };
}
const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) => fireEvent.click(button(name));
test("server is read-only for sites and preserves proxy preparation", async () => {
  const { actions } = await renderSection();
  const link = screen.getByRole("link", { name: "Production · app.example.com" });
  expect(link.getAttribute("href")).toContain("/projects/project?space=production&site=site");
  screen.getByText("bbbbbbb");
  expect(screen.queryByText("Deploy image") === null).toBe(true);
  expect(screen.queryByText("Unlink site") === null).toBe(true);
  fireEvent.click(screen.getByText("Prepare the production proxy"));
  const image = screen.getByLabelText("Fadogen Caddy image");
  fireEvent.change(image, { target: { value: "  " } });
  expect(button("Prepare proxy").hasAttribute("disabled")).toBe(true);
  const ref = "ghcr.io/example/caddy@sha256:" + "a".repeat(64);
  fireEvent.change(image, { target: { value: ref } });
  click("Prepare proxy");
  await screen.findByRole("alert");
  expect(actions[0]).toEqual(["prepare_production_proxy", { serverId: server.id, image: ref }]);
});

test("team sites without a local checkout still open production controls", async () => {
  await renderSection(true);
  click("Production · app.example.com");
  button("Generate workflow");
  click("Back to sites");
  expect(document.activeElement === button("Production · app.example.com")).toBe(true);
});

test("a blocked site reports the current cause and disappears after recovery", async () => {
  mockIPC(() => null);
  const view = (blockedSiteSecrets: Team["blockedSiteSecrets"]) => (
    <SiteSecretsBlockedNotice team={{ ...team, deploymentSites: [linked], blockedSiteSecrets }} />
  );
  const { rerender } = await renderWithProviders(
    view([{ siteId: linked.id, reason: "recoveryRequired" }]),
  );
  expect(screen.getByRole("status").textContent).toContain("A member removal");
  expect(screen.getByRole("status").textContent).toContain(linked.configuration.domain);
  rerender(view([{ siteId: linked.id, reason: "concurrentIssuances" }]));
  expect(screen.getByRole("status").textContent).toContain("Two devices");
  rerender(view([]));
  expect(screen.queryByRole("status") === null).toBe(true);
});

test("a preview environment reports its previews instead of a deployment", async () => {
  const environment = { ...linked, id: "env", environment: "preview" as const };
  const preview = { ...deployed, id: "env-pr-7", domain: "pr-7.example.com" };
  mockIPC((command) => (command === "list_http_sites" ? [preview] : null));
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [environment],
  });
  client.setQueryData(projectKeys.list(), []);
  client.setQueryData(siteQuery(team.id, server.id).queryKey, [preview]);
  await renderWithProviders(withRouter(<ServerSitesSection server={server} />), { client });
  screen.getByText(/Pull request previews · 1 preview running/);
  expect(screen.queryByText("Not deployed yet.") === null).toBe(true);
  click("Production · " + environment.configuration.domain);
  screen.getByRole("heading", { name: "Pull request previews" });
  screen.getByRole("list", { name: "Previews" });
});
