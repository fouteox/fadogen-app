import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, within, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands, type AppError, type MockCommandHandlers } from "@/bindings";
import type { DeploymentSite, ServerTunnel, SiteDeployment, Team } from "@/types";
// The translator `main.tsx` initializes, which the error messages read
// outside the React tree.
import i18n from "@/i18n";

import { projectKeys, teamKeys, profileKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { project } from "@/test/project";
import { server } from "@/test/server";
import { withRouter } from "@/test/router";
import { team } from "@/test/team";
import { linked, deployed } from "@/test/production";
import { ProjectProduction } from "@/components/projects/project-production";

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
  document.getElementById("test-production-actions")?.remove();
  clearMocks();
  // The translator outlives a test.
  await i18n.changeLanguage("en");
});

type LinkArgs = Parameters<MockCommandHandlers["linkHttpSite"]>[0];

/** The commands the section sends on its own, apart from the user's actions. */
const READS = ["listHttpSites", "resolveCurrentTeam"];

/**
 * The section under mocked commands whose `linkHttpSite` answers `link`, and
 * whose team, read again once a link settles, holds the sites it linked.
 * `handlers` answers what a test triggers beyond that.
 */
async function renderSection(
  link: () => DeploymentSite,
  language = "en",
  options: {
    observed?: SiteDeployment[];
    handlers?: Partial<MockCommandHandlers>;
    target?: typeof server;
    sites?: DeploymentSite[];
    siteId?: string;
    onSiteChange?: (id: string) => void;
    servers?: (typeof server)[];
    member?: boolean;
    noServer?: boolean;
  } = {},
) {
  const target = options.target ?? server;
  const links: LinkArgs[] = [];
  const linkedSites: DeploymentSite[] = [...(options.sites ?? [])];
  const current: Team = {
    ...team,
    servers: options.noServer ? [] : (options.servers ?? [target]),
    deploymentSites: linkedSites,
    role: options.member ? "member" : "admin",
  };
  const { calls } = mockCommands({
    linkHttpSite: (args) => {
      links.push(args);
      const site = link();
      linkedSites.push(site);
      return site;
    },
    listHttpSites: () => options.observed ?? [],
    resolveCurrentTeam: () => current,
    ...options.handlers,
  });
  /** What the user's actions sent, links aside: `links` holds those. */
  const actions = () =>
    calls.filter(({ command }) => command !== "linkHttpSite" && !READS.includes(command));
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), current);
  client.setQueryData(profileKeys.githubConnected(), false);
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(["http-sites", team.id, target.id], options.observed ?? []);
  const toolbar = document.createElement("div");
  toolbar.id = "test-production-actions";
  document.body.append(toolbar);
  const { container } = await renderWithProviders(
    withRouter(
      <ProjectProduction
        project={project}
        actions={toolbar}
        siteId={options.siteId}
        onSiteChange={options.onSiteChange}
      />,
    ),
    {
      client,
      language,
    },
  );
  if (!options.sites && !options.noServer && !options.member) {
    fireEvent.click(toolbar.querySelector("button")!);
    const advanced = container.querySelector("details");
    if (advanced) advanced.open = true;
  }
  return { links, actions, container, client };
}

/** Fills the link form by its fields, whatever the language of the app. */
function fillSite(container: HTMLElement, dns01: boolean) {
  const fill = (id: string, value: string) =>
    fireEvent.change(container.querySelector(`#${id}`)!, { target: { value } });

  fill("deploy-site", "my-app");
  fill("deploy-domain", "app.example.com");
  fill("deploy-repository", "ghcr.io/acme/app");
  if (dns01) fireEvent.click(container.querySelector("#deploy-dns01")!);
  fireEvent.submit(container.querySelector("form")!);
}

test("linking reveals all invalid fields and focuses the first remaining error", async () => {
  const { links, container } = await renderSection(() => linked);
  const input = (name: string) => container.querySelector<HTMLInputElement>(`[name="${name}"]`)!;
  const change = (name: string, value: string) =>
    fireEvent.change(input(name), { target: { value } });
  const submit = () => fireEvent.submit(container.querySelector("form")!);
  const options = container.querySelector("details")!;
  change("domain", "https://app.example.com");
  change("repository", "other/app");
  change("id", "my app");
  change("healthPath", "ready");
  change("greenPort", input("bluePort").value);
  options.open = false;
  submit();
  expect(options.open).toBe(true);
  for (const name of ["domain", "repository", "id", "healthPath", "bluePort", "greenPort"]) {
    const field = input(name);
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(
      Boolean(document.getElementById(field.getAttribute("aria-describedby")!)?.textContent),
    ).toBe(true);
  }
  for (const [name, value] of [
    ["domain", " APP.Example.com "],
    ["repository", " GHCR.IO/Acme/app "],
    ["id", "my-app"],
    ["healthPath", "/ready"],
  ] as const) {
    expect(document.activeElement === input(name)).toBe(true);
    change(name, value);
    expect(input(name).hasAttribute("aria-invalid")).toBe(false);
    submit();
  }
  expect(links.length).toBe(0);
  expect(document.activeElement === input("bluePort")).toBe(true);
  change("greenPort", "19001");
  expect(container.querySelectorAll("[aria-invalid=true]").length).toBe(0);
  submit();
  await waitFor(() => expect(links.length).toBe(1));
  expect(links[0]).toMatchObject({
    site: { domain: "app.example.com", repository: "ghcr.io/acme/app", greenPort: 19001 },
  });
});

const OPT_IN = "Issue the certificate through DNS-01, before the domain points to this server";

const tunnel: ServerTunnel = {
  integrationId: "cloudflare",
  zoneId: "zone",
  zoneName: "example.com",
  sshSubdomain: "ssh",
  tunnelId: "tunnel",
  tunnelToken: null,
  dnsRecordId: "record",
  previousTunnelId: null,
  previousTunnelToken: null,
};

test("a tunneled server links its sites through its tunnel, without DNS-01", async () => {
  const { links, container } = await renderSection(() => linked, "en", {
    target: { ...server, tunnel },
  });
  expect(screen.queryByText(/requires a provisioned server/) === null).toBe(true);
  screen.getByText(/Linking creates the DNS record/);
  expect(container.querySelector("#deploy-dns01") === null).toBe(true);
  fillSite(container, false);
  await waitFor(() => expect(links.length).toBe(1));
  expect(links[0]!.dns01).toBe(false);
});

test("links a site without DNS-01 unless it is chosen", async () => {
  const { links, container } = await renderSection(() => linked);
  expect((screen.getByLabelText(OPT_IN) as HTMLInputElement).checked).toBe(false);
  fillSite(container, false);

  await waitFor(() => expect(links.length).toBe(1));
  expect(links[0].environment).toBe("production");
  expect(links[0].dns01).toBe(false);
  expect(links[0].site).toEqual({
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
  const { container, links } = await renderSection(() => linked);
  for (const [id, value] of [
    ["port", "9000"],
    ["blue", "19001"],
    ["green", "19002"],
  ]) {
    fireEvent.change(container.querySelector(`#deploy-${id}`)!, { target: { value } });
  }
  fillSite(container, true);
  const another = await screen.findByRole("button", { name: "Link another site" });
  expect(links[0].site).toMatchObject({ containerPort: 9000, bluePort: 19001, greenPort: 19002 });
  await waitFor(() => expect(another.hasAttribute("disabled")).toBe(false));
  fireEvent.click(another);
  expect((screen.getByLabelText("Domain") as HTMLInputElement).value).toBe("");
  expect((screen.getByLabelText(OPT_IN) as HTMLInputElement).checked).toBe(false);
  expect((screen.getByLabelText("Blue host port") as HTMLInputElement).value).toBe("18082");
});

test("sends the DNS-01 opt-in apart from the site request", async () => {
  const { links, container } = await renderSection(() => linked);
  fillSite(container, true);

  await waitFor(() => expect(links.length).toBe(1));
  expect(links[0].dns01).toBe(true);
  expect(links[0].site).not.toHaveProperty("dns01");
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

test("the project form keeps advanced host ports and readiness path", async () => {
  const { links } = await renderSection(() => linked);
  const fields = {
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
  await screen.findByText("Not deployed yet.");
  expect(links[0]).toMatchObject({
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

const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) => fireEvent.click(button(name));
const target = { serverId: server.id, siteId: linked.id };

test("a project without a server offers navigation instead of an unusable form", async () => {
  await renderSection(() => linked, "en", { noServer: true });
  screen.getByRole("link", { name: "View servers" });
  screen.getByRole("link", { name: "Connect GitHub in Settings" });
  expect(screen.queryByRole("button", { name: "Link to a server" }) === null).toBe(true);
});

test("members can read links without server actions", async () => {
  await renderSection(() => linked, "en", { member: true, sites: [linked] });
  screen.getByText(linked.configuration.repository);
  expect(screen.queryAllByRole("button")).toHaveLength(0);
});

test("rapid workflow clicks open only one save dialog", async () => {
  const { actions } = await renderSection(() => linked, "en", {
    sites: [linked],
    handlers: { generateSiteWorkflow: () => "name: demo", exportSiteWorkflow: () => null },
  });
  click("Generate workflow");
  const download = await screen.findByRole("button", { name: "Download workflow" });
  await waitFor(() => expect(download.hasAttribute("disabled")).toBe(false));
  fireEvent.click(download);
  fireEvent.click(download);
  await waitFor(() => expect(actions().length).toBe(2));
  expect(actions().map(({ command }) => command)).toEqual([
    "generateSiteWorkflow",
    "exportSiteWorkflow",
  ]);
});

test("only a saved file announces its path, even after retrying or switching sites", async () => {
  const path = "/work/.github/workflows/app.yml";
  let result: string | null = path;
  let fail = false;
  await renderSection(() => linked, "en", {
    sites: [linked, { ...linked, id: "second" }],
    handlers: {
      generateSiteWorkflow: () => "name: demo",
      exportSiteWorkflow: () => {
        if (fail) throw new Error("offline");
        return result;
      },
    },
  });
  click("Generate workflow");
  const hint = await screen.findByText(/save the file in .github\/workflows/);
  expect(hint.textContent).toContain(linked.configuration.domain);
  expect(hint.textContent).toContain(server.ip);
  const download = async () => {
    await waitFor(() => expect(button("Download workflow").hasAttribute("disabled")).toBe(false));
    click("Download workflow");
  };
  await download();
  const saved = "Workflow saved to " + path + ".";
  await screen.findByText(saved);
  result = null;
  await download();
  await waitFor(() => expect(screen.queryByText(saved) === null).toBe(true));
  fail = true;
  await download();
  await screen.findByRole("alert");
  expect(screen.queryByText(saved) === null).toBe(true);
  fail = false;
  result = path;
  await download();
  await screen.findByText(saved);
  fireEvent.change(screen.getByLabelText("Select site"), { target: { value: "second" } });
  expect(screen.queryByText(saved) === null).toBe(true);
});

test("workflow tools target a single site and clear its inputs when changing target", async () => {
  const second = {
    ...linked,
    id: "second",
    configuration: { ...linked.configuration, domain: "two.example.com" },
  };
  const { actions } = await renderSection(() => linked, "en", {
    sites: [linked, second],
    observed: [deployed],
    handlers: {
      generateSiteWorkflow: () => "name: demo",
      exportSiteWorkflow: () => null,
      configureSiteDeploymentKey: () => null,
    },
  });
  expect(screen.queryByRole("button", { name: "Deploy image" }) === null).toBe(true);
  click("Generate workflow");
  const yaml = await screen.findByLabelText<HTMLTextAreaElement>("Generated workflow");
  expect(yaml.readOnly).toBe(true);
  expect(yaml.value).toBe("name: demo");
  await waitFor(() => expect(button("Download workflow").hasAttribute("disabled")).toBe(false));
  click("Download workflow");
  await waitFor(() =>
    expect(actions()[1]).toEqual({ command: "exportSiteWorkflow", args: target }),
  );
  const details = screen.getByLabelText("Dedicated deployment public key").closest("details")!;
  details.open = true;
  const key = screen.getByLabelText("Dedicated deployment public key");
  await waitFor(() => expect(key.hasAttribute("disabled")).toBe(false));
  fireEvent.change(key, { target: { value: "  " } });
  expect(button("Install restricted deployment key").hasAttribute("disabled")).toBe(true);
  const publicKey = "ssh-ed25519 demo";
  fireEvent.change(key, { target: { value: publicKey } });
  click("Install restricted deployment key");
  await waitFor(() =>
    expect(actions()).toEqual([
      { command: "generateSiteWorkflow", args: target },
      { command: "exportSiteWorkflow", args: target },
      { command: "configureSiteDeploymentKey", args: { ...target, publicKey } },
    ]),
  );
  await screen.findByText("Deployment key installed.");
  fireEvent.change(screen.getByLabelText("Dedicated deployment public key"), {
    target: { value: "ssh-ed25519 unsent" },
  });
  const picker = screen.getByLabelText("Select site");
  picker.focus();
  fireEvent.change(picker, { target: { value: "second" } });
  expect(document.activeElement === picker).toBe(true);
  expect(screen.queryByLabelText("Generated workflow") === null).toBe(true);
  expect(screen.getByLabelText<HTMLInputElement>("Dedicated deployment public key").value).toBe("");
  click("Generate workflow");
  await waitFor(() =>
    expect(actions()[3]).toEqual({
      command: "generateSiteWorkflow",
      args: { ...target, siteId: "second" },
    }),
  );
});

test("a pending removal blocks workflow generation and keeps retry available", async () => {
  const { client } = await renderSection(() => linked, "en", {
    sites: [linked],
    observed: [deployed],
  });
  button("Generate workflow");
  client.setQueryData(["http-sites", team.id, server.id], [{ ...deployed, active: "removing" }]);
  await screen.findByText("Retry removal");
  expect(screen.queryByText("Generate workflow") === null).toBe(true);
});

test("canceling a named unlink sends no command and confirming sends one", async () => {
  const { actions } = await renderSection(() => linked, "en", {
    sites: [linked],
    handlers: { removeHttpSite: () => null },
  });
  fireEvent.click(screen.getByText("Site details"));
  click("Unlink site");
  const dialog = await screen.findByRole("dialog");
  expect(dialog.textContent).toContain(linked.configuration.domain);
  fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(actions()).toHaveLength(0);
  click("Unlink site");
  fireEvent.click(
    within(await screen.findByRole("dialog")).getByRole("button", { name: "Unlink site" }),
  );
  await waitFor(() => expect(actions()).toEqual([{ command: "removeHttpSite", args: target }]));
});

test("failed unlink stays in the dialog and retry targets the same site", async () => {
  let attempts = 0;
  await renderSection(() => linked, "en", {
    sites: [{ ...linked, removalRequested: true }],
    handlers: {
      removeHttpSite: () => {
        if (++attempts === 1) throw new Error("offline");
        return null;
      },
    },
  });
  click("Retry removal");
  const dialog = within(await screen.findByRole("dialog"));
  const confirm = () => fireEvent.click(dialog.getByRole("button", { name: "Retry removal" }));
  confirm();
  await dialog.findByRole("alert");
  confirm();
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(attempts).toBe(2);
});

test("linking focuses the first editable field and cancel restores the toolbar", async () => {
  await renderSection(() => linked);
  expect(document.activeElement?.id).toBe("deploy-domain");
  click("Cancel");
  expect(document.activeElement === button("Link to a server")).toBe(true);
});

test("a removal intent published during a failed unlink keeps the confirmation open", async () => {
  const { client } = await renderSection(() => linked, "en", {
    sites: [linked],
    handlers: {
      removeHttpSite: () => {
        throw new Error("offline");
      },
    },
  });
  fireEvent.click(screen.getByText("Site details"));
  click("Unlink site");
  const dialog = within(await screen.findByRole("dialog"));
  fireEvent.click(dialog.getByRole("button", { name: "Unlink site" }));
  await dialog.findByRole("alert");
  client.setQueryData(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [{ ...linked, removalRequested: true }],
  });
  await dialog.findByRole("button", { name: "Retry removal" });
  screen.getByRole("dialog");
  dialog.getByRole("alert");
});

test("links a preview environment on a free range of ports, without DNS-01", async () => {
  const { links, container } = await renderSection(() => linked);
  fireEvent.change(container.querySelector("#deploy-environment")!, {
    target: { value: "preview" },
  });
  expect(container.querySelector("#deploy-dns01") === null).toBe(true);
  expect((screen.getByLabelText("First preview host port") as HTMLInputElement).value).toBe(
    "19000",
  );
  expect((screen.getByLabelText("Last preview host port") as HTMLInputElement).value).toBe("19019");
  fillSite(container, false);
  await waitFor(() => expect(links.length).toBe(1));
  expect(links[0].environment).toBe("preview");
  expect(links[0].dns01).toBe(false);
  expect(links[0].site).toMatchObject({ bluePort: 19000, greenPort: 19019 });
});

test("a tunneled server offers no preview environment", async () => {
  const { container } = await renderSection(() => linked, "en", {
    target: { ...server, tunnel },
  });
  expect(container.querySelector("#deploy-environment") === null).toBe(true);
});

test("a preview environment lists its previews and takes its key before any deployment", async () => {
  const environment: DeploymentSite = {
    ...linked,
    environment: "preview",
    configuration: {
      ...linked.configuration,
      domain: "preview.example.com",
      bluePort: 19000,
      greenPort: 19019,
      dns01: null,
    },
  };
  const observed: SiteDeployment[] = [
    {
      id: environment.id + "-pr-7",
      domain: "pr-7.preview.example.com",
      active: "blue",
      image: "ghcr.io/acme/app:" + "a".repeat(40),
      previousImage: null,
    },
  ];
  const { actions, container } = await renderSection(() => linked, "en", {
    sites: [environment],
    observed,
    handlers: { configureSiteDeploymentKey: () => null },
  });
  await screen.findByRole("heading", { name: "Pull request previews" });
  expect(screen.getByRole("list", { name: "Previews" }).textContent).toContain(
    "#7pr-7.preview.example.com",
  );
  expect(screen.getAllByRole("status")[0]!.textContent).toBe("1 preview running");
  expect(container.querySelector("#deploy-key") === null).toBe(true);
  fireEvent.change(container.querySelector("#preview-key")!, {
    target: { value: "ssh-ed25519 AAAA preview" },
  });
  fireEvent.click(screen.getAllByRole("button", { name: "Install the preview key" }).at(-1)!);
  await screen.findByText("Preview key installed.");
  expect(actions().some(({ command }) => command === "configureSiteDeploymentKey")).toBe(true);
});

test("a delayed key installation keeps its server busy across site changes and reports only on its site", async () => {
  const install = Promise.withResolvers<null>();
  const other = {
    ...linked,
    id: "second",
    configuration: {
      ...linked.configuration,
      id: "second",
      domain: "second.example.com",
      bluePort: 18082,
      greenPort: 18083,
    },
  };
  const { actions } = await renderSection(() => linked, "en", {
    sites: [linked, other],
    observed: [deployed, { ...deployed, id: other.id, domain: other.configuration.domain }],
    handlers: { configureSiteDeploymentKey: () => install.promise },
  });
  const switchTo = (value: string) =>
    fireEvent.change(screen.getByLabelText("Select site"), { target: { value } });
  const key = () => screen.getByLabelText<HTMLInputElement>("Dedicated deployment public key");
  const submit = "Install restricted deployment key";
  const busy = "Installing a deployment key on this server…";
  const done = "Deployment key installed.";
  key().closest("details")!.open = true;
  fireEvent.change(key(), { target: { value: "ssh-ed25519 demo" } });
  click(submit);
  await screen.findByText(busy);
  for (const id of [other.id, linked.id]) {
    switchTo(id);
    expect(key().disabled).toBe(true);
    fireEvent.click(screen.getByText("Site details"));
    expect(button("Unlink site").hasAttribute("disabled")).toBe(true);
  }
  switchTo(other.id);
  install.resolve(null);
  await waitFor(() => expect(key().disabled).toBe(false));
  expect(screen.queryByText(done) === null).toBe(true);
  switchTo(linked.id);
  await screen.findByText(done);
  fireEvent.change(key(), { target: { value: "ssh-ed25519 new" } });
  expect(screen.queryByText(done) === null).toBe(true);
  expect(actions()).toEqual([
    { command: "configureSiteDeploymentKey", args: { ...target, publicKey: "ssh-ed25519 demo" } },
  ]);
});

const peerSite = {
  ...linked,
  configuration: { ...linked.configuration, projectId: "peer", id: "app" },
};

test("a peer linking a site refreshes untouched defaults without clearing the draft", async () => {
  const { client, links, container } = await renderSection(() => linked);
  const input = (name: string) => screen.getByLabelText<HTMLInputElement>(name);
  fireEvent.change(input("Domain"), { target: { value: "work.example.com" } });
  fireEvent.change(input("GHCR repository"), { target: { value: "ghcr.io/acme/app" } });
  fireEvent.click(input(OPT_IN));
  client.setQueryData<Team>(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [peerSite],
  });
  await waitFor(() => expect(input("Site name").value).toBe("app-2"));
  expect(input("Blue host port").value).toBe("18082");
  expect(input("Green host port").value).toBe("18083");
  fireEvent.submit(container.querySelector("form")!);
  await waitFor(() => expect(links.length).toBe(1));
  expect(links[0]).toMatchObject({
    dns01: true,
    site: {
      id: "app-2",
      domain: "work.example.com",
      repository: "ghcr.io/acme/app",
      bluePort: 18082,
      greenPort: 18083,
    },
  });
});

test("a peer claiming a manually entered port reveals the conflict before any IPC", async () => {
  const { client, links, container } = await renderSection(() => linked);
  fireEvent.change(screen.getByLabelText("Domain"), { target: { value: "work.example.com" } });
  fireEvent.change(screen.getByLabelText("GHCR repository"), {
    target: { value: "ghcr.io/acme/app" },
  });
  const port = screen.getByLabelText<HTMLInputElement>("Green host port");
  fireEvent.change(port, { target: { value: "18080" } });
  const options = port.closest("details")!;
  options.open = false;
  client.setQueryData<Team>(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [peerSite],
  });
  await waitFor(() =>
    expect(screen.getByLabelText<HTMLInputElement>("Blue host port").value).toBe("18082"),
  );
  fireEvent.submit(container.querySelector("form")!);
  expect(port.value).toBe("18080");
  expect(options.open).toBe(true);
  expect(document.activeElement === port).toBe(true);
  expect(port.getAttribute("aria-invalid")).toBe("true");
  expect(screen.getByRole("alert").textContent).toContain("18082 and 18083");
  expect(links.length).toBe(0);
});

const secondary = {
  ...linked,
  id: "second",
  configuration: {
    ...linked.configuration,
    id: "store",
    domain: "store.example.org",
    bluePort: 18082,
    greenPort: 18083,
  },
};

test("a missing or unrelated route target offers only an explicit selection", async () => {
  const selected: string[] = [];
  const unrelated = {
    ...secondary,
    configuration: { ...secondary.configuration, projectId: "unrelated" },
  };
  const { actions } = await renderSection(() => linked, "en", {
    sites: [linked, unrelated],
    siteId: unrelated.id,
    onSiteChange: (id) => selected.push(id),
  });
  screen.getByText("Site unavailable");
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  const picker = screen.getByLabelText<HTMLSelectElement>("Select site");
  expect(picker.value).toBe("");
  fireEvent.change(picker, { target: { value: linked.id } });
  expect(selected).toEqual([linked.id]);
  expect(actions()).toHaveLength(0);
});

test("disappearing implicit targets never switch the commands to another site", async () => {
  const { client } = await renderSection(() => linked, "en", { sites: [linked, secondary] });
  button("Generate workflow");
  client.setQueryData<Team>(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [secondary],
  });
  await screen.findByText("Site unavailable");
  const picker = screen.getByLabelText("Select site");
  expect(document.activeElement === picker).toBe(true);
  expect(screen.queryAllByRole("button")).toHaveLength(0);
  fireEvent.change(picker, { target: { value: secondary.id } });
  expect(document.activeElement === screen.getByTitle(secondary.configuration.domain)).toBe(true);
  button("Generate workflow");
});

test("linking selects and focuses the new site and cancel restores the second link trigger", async () => {
  const targets: string[] = [];
  const { container } = await renderSection(() => linked, "en", {
    onSiteChange: (id) => targets.push(id),
  });
  fillSite(container, false);
  const identity = await screen.findByTitle(linked.configuration.domain);
  expect(targets).toEqual([linked.id]);
  expect(document.activeElement === identity).toBe(true);
  click("Link another site");
  click("Cancel");
  expect(document.activeElement === button("Link another site")).toBe(true);
});

test("a serverless pending removal explains the block and offers the server list", async () => {
  await renderSection(() => linked, "en", {
    noServer: true,
    sites: [{ ...linked, removalRequested: true }],
  });
  screen.getByText("Removal pending");
  screen.getByText(/Removal cannot resume/);
  screen.getByRole("link", { name: "View servers" });
  expect(screen.queryByRole("button", { name: "Retry removal" }) === null).toBe(true);
  button("Copy URL");
});

test("cancel while removing restores the link trigger even without a toolbar action", async () => {
  await renderSection(() => linked, "en", { sites: [{ ...linked, removalRequested: true }] });
  click("Link another site");
  click("Cancel");
  expect(document.activeElement === button("Link another site")).toBe(true);
});

test("identical domains and server names are distinguished through removal", async () => {
  const copy = { ...server, id: "other", ip: "203.0.113.2" };
  const site = {
    ...secondary,
    serverId: copy.id,
    configuration: {
      ...secondary.configuration,
      domain: linked.configuration.domain,
      tunneled: true,
      dns01: null,
    },
  };
  const { actions } = await renderSection(() => linked, "en", {
    sites: [linked, site],
    servers: [server, copy],
    siteId: site.id,
    handlers: { removeHttpSite: () => null },
  });
  const picker = screen.getByLabelText("Select site");
  expect(picker.textContent).toContain(copy.ip);
  fireEvent.click(screen.getByText("Site details"));
  await act(async () => {
    click("Unlink site");
    await new Promise(requestAnimationFrame);
  });
  const dialog = screen.getByRole("dialog");
  expect(dialog.textContent).toContain(copy.ip);
  expect(dialog.textContent).toContain("Cloudflare tunnel route");
  const confirm = within(dialog).getByRole("button", { name: "Unlink site" });
  await act(async () => {
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    await new Promise(requestAnimationFrame);
  });
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(actions()[0]).toEqual({
    command: "removeHttpSite",
    args: { serverId: copy.id, siteId: site.id },
  });
  expect(actions().length).toBe(1);
});
