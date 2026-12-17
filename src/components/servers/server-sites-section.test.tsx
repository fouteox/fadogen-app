import { SiteSecretsBlockedNotice } from "@/components/teams/site-secrets-blocked-notice";
import { afterEach, describe, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, within, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import type { AppError, DeploymentSite, ServerTunnel, Team, SiteDeployment } from "@/bindings";
// The translator `main.tsx` initializes, which the error messages read
// outside the React tree.
import i18n from "@/i18n";
import { ServerSitesSection } from "@/components/servers/server-sites-section";
import { deploymentSitesForServer } from "@/lib/deployment-sites";
import { projectKeys, teamKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { project } from "@/test/project";
import { server } from "@/test/server";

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
async function renderSection(
  link: () => unknown,
  language = "en",
  options: {
    observed?: SiteDeployment[];
    reject?: (command: string) => boolean;
    target?: typeof server;
  } = {},
) {
  const target = options.target ?? server;
  const calls: Record<string, unknown>[] = [];
  const actions: Array<[string, unknown]> = [];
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
        return options.observed ?? [];
      case "resolve_current_team":
        return { ...team, deploymentSites: linkedSites };
      case "list_projects":
        return [project];
      default:
        actions.push([cmd, args]);
        if (options.reject?.(cmd)) throw new Error("offline");
        return cmd === "generate_site_workflow" ? "name: demo" : null;
    }
  });
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), team);
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(["http-sites", team.id, target.id], options.observed ?? []);
  const { container } = await renderWithProviders(<ServerSitesSection server={target} />, {
    client,
    language,
  });
  return { calls, actions, container, client };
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

const tunnel: ServerTunnel = {
  integrationId: "cloudflare",
  zoneId: "zone",
  zoneName: "example.com",
  sshSubdomain: "ssh",
  tunnelId: "tunnel",
  tunnelToken: null,
  dnsRecordId: "record",
};

test("a tunneled server links its sites through its tunnel, without DNS-01", async () => {
  const { calls, container } = await renderSection(() => null, "en", {
    target: { ...server, tunnel },
  });
  expect(screen.queryByText(/requires a provisioned server/) === null).toBe(true);
  screen.getByText(/linking the site creates its DNS record/);
  expect(container.querySelector("#deploy-dns01") === null).toBe(true);
  fillSite(container, false);
  await waitFor(() => expect(calls.length).toBe(1));
  expect(calls[0]!.dns01).toBe(false);
});

test("keeps pending removals visible without a server response and excludes unrelated sites", () => {
  const pending = { ...linked, removalRequested: true };
  const sites = deploymentSitesForServer(server.id, [
    pending,
    { ...linked, id: "removed", removed: true },
    { ...linked, id: "other", serverId: "another-server" },
  ]);
  expect(sites).toEqual([{ site: pending, removing: true, observed: undefined, previews: [] }]);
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
    fireEvent.change(screen.getByLabelText("Image with full commit SHA tag"), {
      target: { value: "ghcr.io/acme/app:" + "a".repeat(40) },
    });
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

test("production confirmation belongs only to the exact image that was reviewed", async () => {
  const { container } = await renderSection(() => linked);
  fillSite(container, false);
  const image = await screen.findByLabelText("Image with full commit SHA tag");
  const deploy = screen.getByRole("button", { name: "Deploy image" });
  const confirm = screen.getByRole("checkbox");
  fireEvent.change(image, { target: { value: "ghcr.io/acme/app:sha-first" } });
  fireEvent.click(confirm);
  await waitFor(() => expect(deploy.hasAttribute("disabled")).toBe(false));
  fireEvent.change(image, { target: { value: "ghcr.io/acme/app:sha-second" } });
  expect(deploy.hasAttribute("disabled")).toBe(true);
  expect((confirm as HTMLInputElement).checked).toBe(false);
});

test("site actions target the linked site and clear its inputs when changing target", async () => {
  const { container, actions } = await renderSection(() => linked);
  fillSite(container, false);
  const image = await screen.findByLabelText("Image with full commit SHA tag");
  const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
  const tag = "ghcr.io/acme/app:" + "a".repeat(40);
  fireEvent.change(image, { target: { value: tag } });
  fireEvent.click(screen.getByRole("checkbox"));
  click("Deploy image");
  const target = { serverId: server.id, siteId: linked.id };
  await waitFor(() =>
    expect(actions).toEqual([
      ["deploy_http_site", { ...target, image: tag, statelessConfirmed: true }],
    ]),
  );
  const details = screen.getByText("GitHub Actions deployment").closest("details")!;
  details.open = true;
  const ready = async (name: string) =>
    waitFor(() =>
      expect(screen.getByRole("button", { name }).hasAttribute("disabled")).toBe(false),
    );
  await ready("Generate workflow");
  click("Generate workflow");
  const workflow = (await screen.findByLabelText("Generated workflow")) as HTMLTextAreaElement;
  expect(workflow.readOnly).toBe(true);
  expect(workflow.value).toBe("name: demo");
  click("Download workflow");
  await waitFor(() => expect(actions[2]).toEqual(["export_site_workflow", target]));
  const key = screen.getByLabelText("Dedicated deployment public key");
  await waitFor(() => expect(key.hasAttribute("disabled")).toBe(false));
  fireEvent.change(key, { target: { value: "  " } });
  expect(
    screen
      .getByRole("button", { name: "Install restricted deployment key" })
      .hasAttribute("disabled"),
  ).toBe(true);
  const publicKey = "ssh-ed25519 demo";
  fireEvent.change(key, { target: { value: publicKey } });
  click("Install restricted deployment key");
  await waitFor(() =>
    expect(actions[3]).toEqual(["configure_site_deployment_key", { ...target, publicKey }]),
  );
  await ready("Link another site");
  click("Link another site");
  expect(screen.queryByLabelText("Generated workflow") === null).toBe(true);
  expect((key as HTMLInputElement).value).toBe("");
  click("Select site");
  expect((screen.getByLabelText("Image with full commit SHA tag") as HTMLInputElement).value).toBe(
    "",
  );
});

test("canceling a named removal sends no command and confirming sends one", async () => {
  const { container, actions } = await renderSection(() => linked);
  fillSite(container, false);
  const remove = await screen.findByRole("button", { name: "Remove site" });
  await waitFor(() => expect(remove.hasAttribute("disabled")).toBe(false));
  expect(screen.getByRole("button", { name: "Rollback" }).hasAttribute("disabled")).toBe(true);
  fireEvent.click(remove);
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain(linked.configuration.domain);
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(actions).toHaveLength(0);
  fireEvent.click(remove);
  fireEvent.click(
    within(await screen.findByRole("dialog")).getByRole("button", { name: "Remove site" }),
  );
  await waitFor(() =>
    expect(actions).toEqual([["remove_http_site", { serverId: server.id, siteId: linked.id }]]),
  );
});

test("uses the project, host ports and readiness path entered by label", async () => {
  const { calls } = await renderSection(() => linked);
  const select = screen.getByLabelText<HTMLSelectElement>("Project");
  fireEvent.change(select, { target: { value: project.id } });
  expect(select.checkValidity()).toBe(true);
  fireEvent.change(select, { target: { value: "" } });
  expect(select.checkValidity()).toBe(false);
  const fields = {
    Project: project.id,
    "Site name": "sample",
    Domain: "work.example.com",
    "GHCR repository": "ghcr.io/acme/demo",
    "Application port": "3000",
    "Blue host port": "19000",
    "Green host port": "19001",
    "Application readiness path": "/health",
  };
  for (const [name, value] of Object.entries(fields))
    fireEvent.change(screen.getByLabelText(name), { target: { value } });
  fireEvent.click(screen.getByRole("button", { name: "Link production site" }));
  await screen.findByText("Production site saved and shared with the team.");
  expect(calls[0]).toMatchObject({
    site: {
      id: "sample",
      projectId: project.id,
      domain: "work.example.com",
      repository: "ghcr.io/acme/demo",
      containerPort: 3000,
      bluePort: 19000,
      greenPort: 19001,
      healthPath: "/health",
    },
  });
});
test("prepares a proxy, reports failure and allows rollback when an older image exists", async () => {
  const observed: SiteDeployment = {
    id: linked.id,
    domain: linked.configuration.domain,
    active: "blue",
    image: "new",
    previousImage: "old",
  };
  const { actions, container } = await renderSection(() => linked, "en", {
    observed: [observed],
    reject: (cmd) => cmd === "prepare_production_proxy",
  });
  for (const name of ["Prepare the production proxy", "GitHub Actions deployment"]) {
    const summary = screen.getByText(name);
    fireEvent.click(summary);
    expect(summary.closest("details")?.open).toBe(true);
  }
  const prepare = screen.getByRole("button", { name: "Prepare proxy" });
  const image = screen.getByLabelText("Fadogen Caddy image");
  fireEvent.change(image, { target: { value: "  " } });
  expect(prepare.hasAttribute("disabled")).toBe(true);
  const ref = "ghcr.io/example/caddy@sha256:" + "a".repeat(64);
  fireEvent.change(image, { target: { value: ref } });
  fireEvent.click(prepare);
  await screen.findByRole("alert");
  expect(actions[0]).toEqual(["prepare_production_proxy", { serverId: server.id, image: ref }]);
  fillSite(container, false);
  const rollback = await screen.findByRole("button", { name: "Rollback" });
  await waitFor(() => expect(rollback.hasAttribute("disabled")).toBe(false));
  expect(rollback.title).toBe("old");
  fireEvent.click(rollback);
  await waitFor(() =>
    expect(actions[1]).toEqual(["rollback_http_site", { serverId: server.id, siteId: linked.id }]),
  );
  await screen.findByRole("status");
});
test("a failed removal stays in the dialog and retry targets the same site", async () => {
  let attempts = 0;
  const { container } = await renderSection(() => ({ ...linked, removalRequested: true }), "en", {
    reject: (cmd) => cmd === "remove_http_site" && ++attempts === 1,
  });
  fillSite(container, false);
  const retry = await screen.findByRole("button", { name: "Retry removal" });
  await waitFor(() => expect(retry.hasAttribute("disabled")).toBe(false));
  expect(screen.getByRole("button", { name: "Select site" }).hasAttribute("disabled")).toBe(true);
  fireEvent.click(retry);
  const dialog = within(await screen.findByRole("dialog"));
  const confirm = () => fireEvent.click(dialog.getByRole("button", { name: "Remove site" }));
  confirm();
  await dialog.findByRole("alert");
  confirm();
  await screen.findByText("Site removed.");
  expect(attempts).toBe(2);
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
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

test("links a preview environment without DNS-01 and lists its previews without deploy controls", async () => {
  const environment: DeploymentSite = {
    ...linked,
    environment: "preview",
    configuration: {
      ...linked.configuration,
      domain: "preview.example.com",
      bluePort: 19000,
      greenPort: 19019,
      dns01: undefined,
    },
  };
  const observed: SiteDeployment[] = [
    {
      id: "site-pr-7",
      domain: "pr-7.preview.example.com",
      active: "blue",
      image: "ghcr.io/acme/app:" + "a".repeat(40),
      previousImage: null,
    },
  ];
  const { calls, container } = await renderSection(() => environment, "en", { observed });
  fireEvent.change(container.querySelector("#deploy-environment")!, {
    target: { value: "preview" },
  });
  expect(container.querySelector("#deploy-dns01")).toBeNull();
  expect((container.querySelector("#deploy-blue") as HTMLInputElement).value).toBe("19000");
  fillSite(container, false);
  await waitFor(() => expect(calls.length).toBe(1));
  expect(calls[0].environment).toBe("preview");
  expect(calls[0].dns01).toBe(false);
  const row = await screen.findByRole("group", { name: "preview.example.com" });
  expect(within(row).getByRole("list", { name: "Previews" }).textContent).toContain(
    "#7 · pr-7.preview.example.com",
  );
  expect(within(row).queryByRole("button", { name: "Rollback" }) === null).toBe(true);
  expect(container.querySelector("#deploy-image") === null).toBe(true);
});
