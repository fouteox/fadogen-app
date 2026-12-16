import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { AppError, DeploymentSite, Project, SiteDeployment, Team } from "@/bindings";
// The translator `main.tsx` initializes, which the error messages read
// outside the React tree.
import i18n from "@/i18n";
import { ServerSitesSection } from "@/components/servers/server-sites-section";
import { deploymentSitesForServer } from "@/lib/deployment-sites";
import { projectKeys, teamKeys } from "@/lib/query-keys";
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
  dnsProviders: [{ provider: "cloudflare", zone: "example.org" }],
  createdAt: "2026-09-27T00:00:00Z",
};

const team: Team = {
  id: "team",
  name: "Team",
  description: null,
  topicId: null,
  integrations: [],
  servers: [server],
  deploymentSites: [],
  members: [],
  memberCount: 1,
  role: "admin",
  rotationRequired: false,
  blockedSiteSecrets: [],
  createdAt: "2026-09-27T00:00:00Z",
  updatedAt: "2026-09-27T00:00:00Z",
};

const project: Project = {
  id: "project",
  path: "/work/app",
  name: "app",
  local_url: "https://app.dev.localhost",
  php_version: "default",
  watched_directory_id: null,
  mode: "native",
  mode_notice_acknowledged: false,
  sharing_password: null,
  sharing_password_hash: null,
  container_port: null,
  octane_port: null,
  octane_admin_port: null,
  process_port: null,
  manual_port: null,
  server: "php",
  container_born_on: false,
  octane: false,
  created_at: "2026-09-27T00:00:00Z",
  updated_at: "2026-09-27T00:00:00Z",
};

/** What `link_http_site` answers when the server holds no token for the zone. */
const TOKEN_MISSING: AppError = {
  kind: "dns01TokenMissing",
  message:
    "This server holds no {{provider}} DNS-01 token for the zone {{zone}}; deposit one first",
  args: { provider: "Cloudflare", zone: "example.com" },
};

/** What it answers when the linking device has no ACME email. */
const EMAIL_MISSING: AppError = {
  kind: "dns01AcmeEmailMissing",
  message: "DNS-01 needs the ACME email, set it in the settings first",
  args: {},
};

afterEach(async () => {
  cleanup();
  clearMocks();
  // The translator outlives a test.
  await i18n.changeLanguage("en");
});

/**
 * The section under a mocked IPC whose `link_http_site` answers `link`, and
 * whose team, read again once a link settles, holds the sites it linked.
 */
async function renderSection(link: () => unknown, language = "en") {
  const calls: Record<string, unknown>[] = [];
  const linkedSites: DeploymentSite[] = [];
  mockIPC((cmd, args) => {
    switch (cmd) {
      case "link_http_site": {
        calls.push(args as Record<string, unknown>);
        const site = link() as DeploymentSite | null;
        if (site) linkedSites.push(site);
        return site;
      }
      case "list_http_sites":
        return [];
      case "resolve_current_team":
        return { ...team, deploymentSites: linkedSites };
      case "list_projects":
        return [project];
      default:
        return null;
    }
  });
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), team);
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(["http-sites", team.id, server.id], []);
  const { container } = await renderWithProviders(<ServerSitesSection server={server} />, {
    client,
    language,
  });
  return { calls, container, client };
}

/** Fills the link form by its fields, whatever the language of the app. */
function fillSite(container: HTMLElement, dns01: boolean) {
  const fill = (id: string, value: string) =>
    fireEvent.change(container.querySelector(`#${id}`)!, { target: { value } });
  fill("deploy-project", project.id);
  fill("deploy-site", "my-app");
  fill("deploy-domain", "app.example.com");
  fill("deploy-repository", "ghcr.io/acme/app");
  if (dns01) fireEvent.click(container.querySelector("#deploy-dns01")!);
  fireEvent.submit(container.querySelector("form")!);
}

const linked: DeploymentSite = {
  id: "site",
  serverId: server.id,
  environment: "production",
  projectName: "app",
  configuration: {
    id: "my-app",
    projectId: project.id,
    domain: "app.example.com",
    repository: "ghcr.io/acme/app",
    containerPort: 8080,
    bluePort: 18080,
    greenPort: 18081,
    healthPath: "/ready",
    dns01: { provider: "cloudflare", zone: "example.com", acmeEmail: "ops@example.com" },
  },
  removalRequested: false,
  removed: false,
  createdAt: "2026-09-27T00:00:00Z",
};

const OPT_IN = "Issue the certificate through DNS-01, before the domain points to this server";

test("keeps pending removals visible without a server response and excludes unrelated sites", () => {
  const pending = { ...linked, removalRequested: true };
  const sites = deploymentSitesForServer(server.id, [
    pending,
    { ...linked, id: "removed", removed: true },
    { ...linked, id: "other", serverId: "another-server" },
  ]);
  expect(sites).toEqual([{ site: pending, removing: true, observed: undefined }]);
});

describe("ServerSitesSection", () => {
  test("links a site without DNS-01 unless it is chosen", async () => {
    const { calls, container } = await renderSection(() => null);
    expect((screen.getByLabelText(OPT_IN) as HTMLInputElement).checked).toBe(false);
    fillSite(container, false);

    await waitFor(() => expect(calls.length).toBe(1));
    expect(calls[0].dns01).toBe(false);
    expect(calls[0].site).toEqual({
      id: "my-app",
      projectId: project.id,
      domain: "app.example.com",
      repository: "ghcr.io/acme/app",
      containerPort: 8080,
      bluePort: 18080,
      greenPort: 18081,
      healthPath: "/ready",
    });
  });

  test("starts a fresh form after linking a site with custom ports and DNS-01", async () => {
    const { container, calls } = await renderSection(() => linked);
    for (const [id, value] of [
      ["port", "9000"],
      ["blue", "19001"],
      ["green", "19002"],
    ]) {
      fireEvent.change(container.querySelector(`#deploy-${id}`)!, { target: { value } });
    }
    fillSite(container, true);
    const another = await screen.findByRole("button", { name: "Link another site" });
    expect(calls[0].site).toMatchObject({ containerPort: 9000, bluePort: 19001, greenPort: 19002 });
    await waitFor(() => expect(another.hasAttribute("disabled")).toBe(false));
    fireEvent.click(another);
    expect((screen.getByLabelText("Domain") as HTMLInputElement).value).toBe("");
    expect((screen.getByLabelText(OPT_IN) as HTMLInputElement).checked).toBe(false);
    expect((screen.getByLabelText("Blue host port") as HTMLInputElement).value).toBe("18080");
  });

  test("sends the DNS-01 opt-in apart from the site request", async () => {
    const { calls, container } = await renderSection(() => null);
    fillSite(container, true);

    await waitFor(() => expect(calls.length).toBe(1));
    expect(calls[0].dns01).toBe(true);
    expect((calls[0].site as { dns01?: unknown }).dns01 ?? null).toBeNull();
  });

  // In English an untranslated kind would still show the backend's own
  // sentence: French tells the translated refusal apart.
  test("states in the form, in the language of the app, why DNS-01 was refused", async () => {
    await i18n.changeLanguage("fr");
    const { container } = await renderSection(() => {
      throw TOKEN_MISSING;
    }, "fr");
    fillSite(container, true);

    await waitFor(() =>
      expect(
        screen.queryByText(/aucun jeton DNS-01 Cloudflare pour la zone example\.com/) !== null,
      ).toBe(true),
    );
  });

  test("states a refusal without arguments in the language of the app", async () => {
    await i18n.changeLanguage("fr");
    const { container } = await renderSection(() => {
      throw EMAIL_MISSING;
    }, "fr");
    fillSite(container, true);

    await waitFor(() => expect(screen.queryByText(/e-mail ACME/) !== null).toBe(true));
    expect(container.querySelector<HTMLInputElement>("#deploy-domain")?.value).toBe(
      "app.example.com",
    );
    expect(container.querySelector<HTMLInputElement>("#deploy-dns01")?.checked).toBe(true);
  });

  test("shows the DNS-01 binding of a linked site", async () => {
    const { container } = await renderSection(() => linked);
    fillSite(container, true);

    await waitFor(() =>
      expect(screen.queryByText("DNS-01 · cloudflare · example.com") !== null).toBe(true),
    );
  });

  test("blocks deployment when the server starts removing the selected site", async () => {
    const { container, client } = await renderSection(() => linked);
    fillSite(container, true);
    const deploy = await screen.findByRole("button", { name: "Deploy image" });
    fireEvent.click(container.querySelector('form input[type="checkbox"]')!);
    await waitFor(() => expect(deploy.hasAttribute("disabled")).toBe(false));

    const removing: SiteDeployment = {
      id: linked.id,
      domain: linked.configuration.domain,
      active: "removing",
      image: "ghcr.io/acme/app:old",
      previousImage: null,
    };
    client.setQueryData(["http-sites", team.id, server.id], [removing]);
    await screen.findByText("Retry removal");
    expect(deploy.hasAttribute("disabled")).toBe(true);
    expect(screen.getByText("Generate workflow").hasAttribute("disabled")).toBe(true);
  });
});
