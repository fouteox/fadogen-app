import { linked, deployed } from "@/test/production";
import { afterEach, expect, test } from "bun:test";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { createRouter, createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { routeTree } from "@/routeTree.gen";

import { sent } from "@/test/calls";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { project } from "@/test/project";
import { useServiceOpsStore } from "@/stores/service-operations";
import { MARIADB, resetServiceOperations } from "@/test/datastore";
import { server } from "@/test/server";
import { member, team } from "@/test/team";
import { SETTINGS } from "@/test/settings";
import {
  ideKeys,
  tunnelKeys,
  projectKeys,
  teamKeys,
  settingsKeys,
  watchedDirectoryKeys,
  identityKeys,
  appKeys,
  profileKeys,
  modeKeys,
  caddyKeys,
  vpKeys,
  singletonServiceKeys,
  datastoreKeys,
  integrationKeys,
  serverKeys,
  phpKeys,
} from "@/lib/query-keys";
import { chooseOption } from "@/test/select";
import { EMPTY_NATIVE_PLAN } from "@/lib/native-plan";
import {
  mockCommands,
  type MockCommandHandlers,
  type MailpitStatusResponse_Serialize,
  type PhpConfig,
  type ProjectPodState_Serialize as ProjectPodState,
  type ServiceCredentials,
  type IdeInfo,
  type TunnelState,
  type ProviderInfo,
  type VpEnvList,
} from "@/bindings";
import type {
  CaddyStatusResponse,
  CompanionToolInfo,
  GarageStatusResponse,
  Integration,
  PhpVersion,
  Project,
  ReverbStatusResponse,
  Server,
  ServiceVersionInfo,
  ShellWarning,
  TypesenseStatusResponse,
  VpEnvListRemote,
} from "@/types";
import { catalogUnit, fullProject, IDENTITY, modeStatus } from "@/test/units";
import { MACOS_BUILDS, mockPlatform } from "@/test/platform";
import { mockPlugins } from "@/test/plugins";

/** What the native workspace of a project reads as it opens. */
const workspace = {
  projectProcesses: () => [],
  manualProcesses: () => [],
  getNativeOctaneState: () => ({ state: "off" }),
} satisfies Partial<MockCommandHandlers>;
const mailpit: MailpitStatusResponse_Serialize = {
  status: "running",
  startupError: null,
  smtpPort: 1025,
  uiPort: 8025,
};
const composer: CompanionToolInfo = {
  version: "2.8",
  is_installed: true,
  latest_version: "2.9",
  update_available: true,
};

let restore = () => {};
afterEach(async () => {
  cleanup();
  await new Promise((r) => setTimeout(r, 0));
  clearMocks();
  restore();
  resetServiceOperations();
});
async function mount(
  options: {
    handlers?: Partial<MockCommandHandlers>;
    plugins?: Parameters<typeof mockPlugins>[0];
    hasTeam?: boolean;
    additionalTeams?: (typeof team)[];
  } = {},
) {
  const teams = options.hasTeam === false ? [] : [team, ...(options.additionalTeams ?? [])];
  restore = mockPlatform("macos");
  const mode = modeStatus([]);
  const caddy: CaddyStatusResponse = { status: "stopped", startupError: null };
  const empty: GarageStatusResponse & ReverbStatusResponse & TypesenseStatusResponse = {
    status: "not_installed",
    startupError: null,
    config: null,
    latestVersion: null,
    updateAvailable: false,
  };
  const env: VpEnvList & VpEnvListRemote = {
    node: [],
    package_managers: { npm: [], pnpm: [], yarn: [], bun: [] },
  };
  const { calls } = mockCommands({ listTeams: () => teams, ...options.handlers });
  mockPlugins(options.plugins ?? {});
  const client = testQueryClient();
  client.setQueryData(projectKeys.list(), []);
  client.setQueryData(watchedDirectoryKeys.list(), []);
  client.setQueryData(settingsKeys.all, SETTINGS);
  client.setQueryData(teamKeys.list(), teams);
  client.setQueryData(teamKeys.currentTeam(), teams[0] ?? null);
  client.setQueryData(teamKeys.detail(team.id), { ...team, members: [member] });
  client.setQueryData(identityKeys.publicKey(), "self");
  client.setQueryData(appKeys.version(), "1.0.0");
  client.setQueryData(profileKeys.githubConnected(), false);
  client.setQueryData(modeKeys.status(), mode);
  client.setQueryData(modeKeys.nativeBuilds(), MACOS_BUILDS);
  client.setQueryData(caddyKeys.status(), caddy);
  client.setQueryData(vpKeys.status(), "Missing");
  client.setQueryData(vpKeys.envList(), env);
  client.setQueryData(vpKeys.envListRemote(), env);
  for (const id of ["garage", "typesense", "reverb"] as const)
    client.setQueryData(singletonServiceKeys[id](), empty);
  for (const key of [
    datastoreKeys.databases(),
    datastoreKeys.caches(),
    datastoreKeys.available(),
    datastoreKeys.startupErrors(),
    integrationKeys.list(),
    integrationKeys.providers(),
    integrationKeys.vpsProviders(),
    phpKeys.versions(),
    serverKeys.list(),
  ])
    client.setQueryData(key, []);
  const router = createRouter({
    routeTree,
    history: createMemoryHistory({ initialEntries: ["/projects"] }),
    context: { queryClient: client },
    defaultPendingMinMs: 0,
  });
  await router.load();
  await renderWithProviders(<RouterProvider router={router} />, { client });
  return { router, client, calls };
}
// Supply the layout changes that happy-dom cannot observe.
function mockTextWidths() {
  const Original = globalThis.ResizeObserver;
  const callbacks = new WeakMap<Element, () => void>();
  globalThis.ResizeObserver = class extends Original {
    constructor(private callback: ResizeObserverCallback) {
      super(callback);
    }
    override observe(target: Element, options?: ResizeObserverOptions) {
      if (!callbacks.has(target)) callbacks.set(target, () => this.callback([], this));
      super.observe(target, options);
    }
  };
  return {
    resize(target: Element, width: number) {
      Object.defineProperty(target, "scrollWidth", { value: 360, configurable: true });
      Object.defineProperty(target, "clientWidth", { value: width, configurable: true });
      callbacks.get(target)!();
    },
    restore() {
      globalThis.ResizeObserver = Original;
    },
  };
}

test("only clipped project titles enter the tab order and reveal their full text on focus", async () => {
  const { router, client } = await mount({
    handlers: { ...workspace, detectInstalledIdes: () => [], getAllTunnelStatuses: () => ({}) },
  });
  const local = { ...project, name: "Shop for professional customers in western Europe" };
  client.setQueryData(projectKeys.list(), [local]);
  client.setQueryData(projectKeys.detail(local.id), local);
  const layout = mockTextWidths();
  try {
    await act(async () => {
      await router.navigate({ to: "/projects/$id", params: { id: local.id } });
    });
    const heading = await screen.findByRole("heading", { level: 1, name: local.name });
    expect(heading.hasAttribute("tabindex")).toBe(false);
    await act(async () => layout.resize(heading, 150));
    expect(heading.tabIndex).toBe(0);
    fireEvent.keyDown(document.body, { key: "Tab" });
    await act(async () => heading.focus());
    expect(document.activeElement === heading).toBe(true);
    const popup = () => document.querySelector('[data-slot="tooltip-content"][data-open]');
    await waitFor(() => expect(popup()?.textContent).toBe(local.name));
    await act(async () => heading.blur());
    await act(async () => layout.resize(heading, 360));
    expect(heading.hasAttribute("tabindex")).toBe(false);
    await waitFor(() => expect(popup() === null).toBe(true));
  } finally {
    layout.restore();
  }
});
test("the folder tooltip follows clipping without losing keyboard focus", async () => {
  const { router, client } = await mount({
    handlers: { ...workspace, detectInstalledIdes: () => [], getAllTunnelStatuses: () => ({}) },
  });
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(projectKeys.detail(project.id), project);
  const layout = mockTextWidths();
  try {
    await act(async () => {
      await router.navigate({ to: "/projects/$id", params: { id: project.id } });
    });
    const folder = await screen.findByRole("button", { name: "Show folder" });
    const path = within(folder).getByText(project.path).parentElement!;
    const popup = () => document.querySelector('[data-slot="tooltip-content"][data-open]');
    await act(async () => layout.resize(path, 360));
    fireEvent.keyDown(document.body, { key: "Tab" });
    await act(async () => folder.focus());
    expect(document.activeElement === folder).toBe(true);
    expect(popup() === null).toBe(true);
    await act(async () => folder.blur());
    await act(async () => layout.resize(path, 359));
    await act(async () => folder.focus());
    await waitFor(() => expect(popup()?.textContent).toBe(project.path));
    await act(async () => layout.resize(path, 360));
    await waitFor(() => expect(popup() === null).toBe(true));
    expect(document.activeElement === folder).toBe(true);
    expect(folder.hasAttribute("title")).toBe(false);
  } finally {
    layout.restore();
  }
});

test("Back from a direct project entry opens the list and focuses its row", async () => {
  const { router, client } = await mount({
    handlers: {
      ...workspace,
      detectInstalledIdes: () => [],
      getAllTunnelStatuses: () => ({}),
      projectActivity: () => ({}),
    },
  });
  const local = { ...project, path: "C:\\work\\north\\client-app", name: "North client app" };
  client.setQueryData(projectKeys.list(), [local]);
  client.setQueryData(projectKeys.detail(local.id), local);
  await act(async () => {
    await router.navigate({ to: "/projects/$id", params: { id: local.id }, replace: true });
  });
  expect(router.history.canGoBack()).toBe(false);
  const reveal = await screen.findByRole("button", { name: "Show folder" });
  expect(reveal.getAttribute("aria-description")).toBe(local.path);
  expect(reveal.hasAttribute("title")).toBe(false);
  fireEvent.click(screen.getByRole("button", { name: "Back" }));
  const entry = await screen.findByRole("link", { name: /North client app · Development/ });
  await waitFor(() => expect(document.activeElement === entry).toBe(true));
  expect(router.state.location.pathname).toBe("/projects");
});
test("navigation opens the directory manager from the empty projects page", async () => {
  const { router } = await mount({ handlers: { getNativeBuilds: () => MACOS_BUILDS } });
  await screen.findByText("No Projects");
  for (const button of screen.getAllByRole("button", { name: "Manage Directories" })) {
    fireEvent.click(button);
    await screen.findByText("No watched directories");
    await closeDialog("Close");
  }
  await go("New Project");
  await act(async () => {
    fireEvent.click(screen.getByTitle("Back"));
  });
  await screen.findByText("No Projects");
  expect(router.state.location.pathname).toBe("/projects");
});
const destinations = [
  ["Servers", "/servers"],
  ["Integrations", "/integrations"],
  ["Databases", "/databases"],
  ["Caches", "/caches"],
  ["Reverb", "/reverb"],
  ["Garage", "/garage"],
  ["Typesense", "/typesense"],
  ["Mail", "/mail"],
  ["Settings", "/settings"],
  ["PHP", "/php"],
  ["JavaScript", "/js"],
  ["Rust", "/rust"],
  ["Go", "/go"],
  ["Dashboard", "/"],
  ["Projects", "/projects"],
] as const;
test("all sidebar links reach their page title with a single active destination", async () => {
  const { router } = await mount({
    handlers: {
      getNativeBuilds: () => MACOS_BUILDS,
      getMailpitLogs: () => [],
      getMailpitStatus: () => mailpit,
      getCaddyLogs: () => [],
      getComposerInfo: () => composer,
      getShellWarnings: () => [],
      getCompiler: () => null,
      checkVpUpdate: () => ({ latest_version: null, update_available: false }),
    },
    plugins: { "plugin:autostart|is_enabled": () => false },
  });
  for (const label of ["Production", "Languages", "Services"])
    expect(screen.getByText(label).textContent).toBe(label);
  for (const [name, path] of destinations) {
    const link = screen.getByRole("link", { name });
    if (["PHP", "JavaScript", "Rust", "Go"].includes(name))
      expect(link.querySelector("svg")?.getAttribute("aria-hidden")).toBe("true");
    await act(async () => {
      fireEvent.click(link);
    });
    await waitFor(() => expect(router.state.location.pathname).toBe(path));
    await waitFor(() => expect(document.querySelector("h1")?.textContent).toBe(name));
    expect(link.getAttribute("aria-current")).toBe("page");
    expect(document.querySelectorAll("[data-slot=sidebar] a[aria-current=page]").length).toBe(1);
  }
}, 15000);
test("arrow keys move across sidebar groups without opening a different page", async () => {
  const { router } = await mount();
  const link = (name: string) => screen.getByRole("link", { name });
  const move = (key: string, name: string) => {
    fireEvent.keyDown(document.activeElement!, { key });
    expect(document.activeElement === link(name)).toBe(true);
  };
  link("Rust").focus();
  move("ArrowDown", "Go");
  move("ArrowDown", "Databases");
  move("ArrowUp", "Go");
  move("End", "Settings");
  move("ArrowDown", "Settings");
  move("Home", "Dashboard");
  move("ArrowUp", "Dashboard");
  expect(router.state.location.pathname).toBe("/projects");
});

test("the sidebar tracks a toolchain download after the user leaves the page", async () => {
  let finish = () => {};
  const { client } = await mount({
    handlers: {
      getCompiler: () => null,
      prepareProjectGo: () =>
        new Promise<null>((resolve) => {
          finish = () => resolve(null);
        }),
    },
  });
  const goProject: Project = { ...project, server: "laravel-go" };
  await go("Go");
  client.setQueryData(projectKeys.list(), [goProject]);
  fireEvent.click(await screen.findByRole("button", { name: "Prepare Go" }));
  const link = screen.getByRole("link", { name: "Go" });
  await waitFor(() => expect(link.getAttribute("aria-busy") === "true").toBe(true));
  await go("Rust");
  expect(link.getAttribute("aria-busy")).toBe("true");
  finish();
  await waitFor(() => expect(link.getAttribute("aria-busy") === "false").toBe(true));
  await go("Go");
  await screen.findByText("Ready");
});

const button = (name: string | RegExp) => screen.getByRole("button", { name });
async function go(name: string | RegExp, title?: string) {
  await act(async () => {
    fireEvent.click(screen.getByRole("link", { name }));
  });
  await waitFor(() =>
    expect(document.querySelector("h1")?.textContent).toBe(title ?? String(name)),
  );
}
async function closeDialog(name = "Cancel") {
  fireEvent.click(button(name));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
}
test("a failed refresh keeps a translated read-only project list and can retry", async () => {
  let failed = true;
  const { client } = await mount({
    handlers: {
      getAllTunnelStatuses: () => ({}),
      projectActivity: () => ({}),
      listProjects: () => {
        if (failed)
          throw {
            kind: "database",
            message: "Database error: {{detail}}",
            args: { detail: "locked" },
          };
        return [project];
      },
    },
  });
  client.setQueryData(projectKeys.list(), [project]);
  await screen.findByText(project.local_url);
  await client.invalidateQueries({ queryKey: projectKeys.list() });
  await screen.findByText("Database error: locked");
  const list = screen.getByRole("list", { name: "Local Projects" });
  expect(list.textContent).toContain(project.local_url);
  expect(within(list).queryAllByRole("link")).toHaveLength(0);
  expect(within(list).queryAllByRole("button")).toHaveLength(0);
  failed = false;
  fireEvent.click(button("Retry"));
  await screen.findByRole("link", { name: /app.dev.localhost/ });
});

test.each([true, false])(
  "Back restores the selected project after a list change, still present %p",
  async (present) => {
    const refresh = Promise.withResolvers<Project[]>();
    const { client, router } = await mount({
      handlers: {
        ...workspace,
        detectInstalledIdes: () => [],
        projectActivity: () => ({}),
        getAllTunnelStatuses: () => ({}),
        listProjects: () => refresh.promise,
      },
    });
    const others = Array.from({ length: 6 }, (_, i) => ({
      ...project,
      id: "p" + i,
      name: "Studio " + i,
      local_url: "https://studio" + i + ".localhost",
    }));
    client.setQueryData(projectKeys.list(), [...others.slice(0, 3), project, ...others.slice(3)]);
    client.setQueryData(projectKeys.detail(project.id), project);
    await screen.findByText(project.local_url);
    const viewport = () => screen.getByRole("list", { name: "Local Projects" }).parentElement!;
    const original = HTMLElement.prototype.getBoundingClientRect;
    // happy-dom has no layout. Model a viewport at y=50 with 64px rows.
    HTMLElement.prototype.getBoundingClientRect = function () {
      if (this.dataset.project && this.parentElement?.parentElement) {
        const index = Array.from(this.parentElement.children).indexOf(this);
        return new DOMRect(
          0,
          50 + index * 64 - this.parentElement.parentElement.scrollTop,
          600,
          64,
        );
      }
      if (this.firstElementChild?.getAttribute("aria-label") === "Local Projects")
        return new DOMRect(0, 50, 600, 100);
      return original.call(this);
    };
    try {
      viewport().scrollTop = 160;
      await go(/app · Development/, project.name);
      const updated = present ? [...others.slice(0, 4), project, ...others.slice(4)] : others;
      client.setQueryDefaults(projectKeys.list(), { staleTime: 0 });
      async function returnToList(delay = false) {
        fireEvent.click(button("Back"));
        await screen.findByText(others[0].local_url);
        if (delay) {
          await waitFor(() => expect(client.isFetching({ queryKey: projectKeys.list() })).toBe(1));
          refresh.resolve(updated);
          await waitFor(() => expect(client.isFetching({ queryKey: projectKeys.list() })).toBe(0));
          client.setQueryDefaults(projectKeys.list(), { staleTime: Infinity });
        }
        const target = screen.getByRole("link", {
          name: present ? /app · Development/ : /Studio 3 · Development/,
        });
        await waitFor(() => expect(document.activeElement === target).toBe(true));
        expect(viewport().scrollTop).toBe(present ? 224 : 160);
        expect(
          target.closest("li")!.getBoundingClientRect().top -
            viewport().getBoundingClientRect().top,
        ).toBe(32);
      }
      await returnToList(true);
      await act(async () => {
        router.history.forward();
      });
      await screen.findByRole("heading", { name: project.name });
      await returnToList();
    } finally {
      HTMLElement.prototype.getBoundingClientRect = original;
    }
  },
);

test("a server can be reached from its row and all four dialogs cancel back to it or the list", async () => {
  const { client, router } = await mount({
    handlers: {
      listSshAgentIdentities: () => [],
      listServerRegions: () => [],
      listServerSizes: () => [],
      listHttpSites: () => [],
    },
  });
  await go("Servers");
  await screen.findByText("No servers");
  const vps: Integration = {
    id: "work",
    provider: "hetzner",
    credentials: "",
    createdAt: server.createdAt,
    rotatedGeneration: 0,
    rotation: null,
  };
  await act(async () => {
    client.setQueryData(integrationKeys.list(), [vps]);
    client.setQueryData(integrationKeys.vpsProviders(), ["hetzner"]);
  });
  fireEvent.click(button("Add server"));
  fireEvent.click(button(/Custom SSH/));
  await screen.findByText("Add custom server");
  await closeDialog();
  await act(async () => {
    client.setQueryData(serverKeys.list(), [server]);
  });
  await screen.findByText("Ready");
  fireEvent.click(button("Add server"));
  await act(async () => {
    fireEvent.click(button(/Cloud provider/));
  });
  await screen.findByText("Create cloud server");
  await closeDialog();
  await go(/srv/, server.name);
  expect(router.state.location.pathname).toBe("/servers/srv");
  await screen.findByText("Server details");
  for (const label of [
    "Custom SSH",
    server.ip!,
    "Ready",
    "Direct (port 22)",
    "cloudflare · example.org",
    "Added",
    "Sites",
  ])
    expect(screen.getByText(label).textContent).toContain(label);
  for (const title of ["Rename server", "Delete server"]) {
    fireEvent.click(button(title));
    expect((await screen.findByRole("dialog")).textContent).toContain(title);
    await closeDialog();
  }
  await act(async () => {
    client.setQueryData(teamKeys.currentTeam(), { ...team, role: "member" });
  });
  await waitFor(() => expect(screen.queryByTitle("Delete server") === null).toBe(true));
  expect(screen.queryByTitle("Rename server") === null).toBe(true);
});
test("team menu navigates to both choices, the team detail and its named member dialogs", async () => {
  const { calls } = await mount({
    handlers: {
      updateMemberRole: () => {
        throw new Error("role refused");
      },
    },
    plugins: { "plugin:log|log": () => {} },
  });
  fireEvent.keyDown(button(/My team/), { key: "ArrowDown" });
  const manage = await screen.findByRole("menuitem", { name: "Manage teams" });
  expect(screen.getByRole("menuitem", { name: /My team/ }).getAttribute("aria-current")).toBe(
    "true",
  );
  await act(async () => {
    fireEvent.click(manage);
  });
  await screen.findByRole("heading", { level: 1, name: "Teams" });
  for (const choice of [/^Create a team/, /^Join a team/]) {
    fireEvent.click(button("Create or join a team"));
    fireEvent.click(button(choice));
    await screen.findByRole("button", { name: "Cancel" });
    await closeDialog();
  }
  await go(/My team/, team.name);
  for (const name of ["Admin", "Member"]) {
    fireEvent.keyDown(button("Role, Camille, Member"), { key: "ArrowDown" });
    fireEvent.click(await screen.findByRole("menuitem", { name }));
    await waitFor(() =>
      expect(sent(calls, "updateMemberRole").at(-1)).toEqual({
        teamId: team.id,
        publicKey: member.publicKey,
        role: name.toLowerCase(),
      }),
    );
    await screen.findByText("role refused");
  }
  for (const title of ["Edit team", "Invite", "Edit member Camille", "Remove member Camille"]) {
    fireEvent.click(button(title));
    await screen.findByRole("dialog");
    await closeDialog();
  }
});
test("the no-team guard allows either path and always returns after cancellation", async () => {
  await mount({ hasTeam: false });
  for (const choice of ["Create a team", "Join a team"]) {
    fireEvent.click(await screen.findByRole("button", { name: choice }));
    fireEvent.click(await screen.findByRole("button", { name: "Cancel" }));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "Cancel" }) === null).toBe(true),
    );
  }
  await screen.findByText("No team found");
});
test("the dashboard exposes its logs and can retry a Caddy start before stopping", async () => {
  const start = Promise.withResolvers<never>();
  let running = false,
    starts = 0;
  const { calls } = await mount({
    handlers: {
      getCaddyLogs: () => ["demo caddy"],
      startCaddy: () => {
        if (++starts === 1) return start.promise;
        running = true;
        return null;
      },
      stopCaddy: () => {
        running = false;
        return null;
      },
      getCaddyStatus: () => ({ status: running ? "running" : "stopped", startupError: null }),
    },
  });
  await go("Dashboard");
  fireEvent.click(button("Logs"));
  await screen.findByText("demo caddy");
  fireEvent.click(button("Logs"));
  expect(screen.queryByText("demo caddy") === null).toBe(true);
  fireEvent.click(button("Start Caddy"));
  await waitFor(() => expect(button("Start Caddy").hasAttribute("disabled")).toBe(true));
  fireEvent.click(button("Start Caddy"));
  expect(starts).toBe(1);
  start.reject(new Error("start failed"));
  await screen.findByText("start failed");
  fireEvent.click(button("Start Caddy"));
  const stop = await screen.findByRole("button", { name: "Stop Caddy" });
  expect(
    screen.getByText("Caddy").parentElement?.previousElementSibling?.getAttribute("data-tone"),
  ).toBe("active");
  fireEvent.click(stop);
  await screen.findByRole("button", { name: "Start Caddy" });
  expect(starts).toBe(2);
  expect(sent(calls, "stopCaddy")).toHaveLength(1);
});
test("mail exposes local variables and clears its log without opening an external site", async () => {
  const urls: string[] = [];
  const { calls } = await mount({
    handlers: {
      getMailpitStatus: () => mailpit,
      getMailpitLogs: () => ["demo mail"],
      clearMailpitLogs: () => {},
    },
    plugins: { "plugin:opener|open_url": ({ url }) => void urls.push(url) },
  });
  await go("Mail");
  await screen.findByText("demo mail");
  await waitFor(() => expect(button("Open Mailpit").hasAttribute("disabled")).toBe(false));
  fireEvent.click(button("Open Mailpit"));
  expect(urls).toEqual(["https://mail.dev.localhost"]);
  fireEvent.click(button("Environment Variables"));
  await screen.findByText(/MAIL_PORT=1025/);
  await closeDialog("Close");
  fireEvent.click(button("Clear logs"));
  await waitFor(() => expect(sent(calls, "clearMailpitLogs")).toHaveLength(1));
});
test("Mail shows the startup error and opens only once the real service is ready", async () => {
  const urls: string[] = [];
  const { client } = await mount({
    handlers: {
      getMailpitLogs: () => [],
      getMailpitStatus: () => ({
        ...mailpit,
        status: "stopped",
        startupError: {
          kind: "portInUse",
          message: "Port busy",
          args: { port: 1025, processInfo: "other server" },
        },
      }),
    },
    plugins: { "plugin:opener|open_url": ({ url }) => void urls.push(url) },
  });
  await go("Mail");
  await screen.findByText("Port 1025 is already in use by other server");
  const open = () => button("Open Mailpit");
  expect(open().hasAttribute("disabled")).toBe(true);
  open().click();
  expect(urls).toEqual([]);
  client.setQueryData(singletonServiceKeys.mailpit(), { ...mailpit, status: "stopped" });
  await waitFor(() => expect(screen.queryByText(/Port 1025 is already/) === null).toBe(true));
  expect(open().hasAttribute("disabled")).toBe(true);
  client.setQueryData(singletonServiceKeys.mailpit(), mailpit);
  await waitFor(() => expect(open().hasAttribute("disabled")).toBe(false));
  fireEvent.click(open());
  expect(urls).toEqual(["https://mail.dev.localhost"]);
});
test("an empty catalogue can fail on refresh, retry, and open the chosen provider", async () => {
  let reads = 0;
  const provider: ProviderInfo = {
    type: "bunny",
    displayName: "Bunny",
    authMethod: "api_key",
    capabilities: ["dns"],
  };
  const { client } = await mount({
    handlers: {
      getProviders: () => {
        if (++reads === 1) throw new Error("offline");
        return [provider];
      },
      listIntegrations: () => [],
      getProviderCapabilities: () => provider.capabilities,
    },
  });
  await go("Integrations");
  await screen.findByText("No providers available");
  fireEvent.click(button("Refresh"));
  await screen.findByText("offline");
  fireEvent.click(button("Retry"));
  fireEvent.click(await screen.findByRole("button", { name: "Open Bunny" }));
  await screen.findByLabelText("API Key");
  await closeDialog();
  await act(async () => {
    client.setQueryData(teamKeys.currentTeam(), null);
  });
  await screen.findByText("No team selected");
  await go("Servers");
  await screen.findByText("Select a team first to manage servers.");
});
test("settings cards and first launch are reachable under the application layout", async () => {
  const { client } = await mount({
    handlers: {
      updateSettings: () => {
        throw new Error("offline");
      },
    },
    plugins: { "plugin:autostart|is_enabled": () => false },
  });
  await go("Settings");
  await screen.findByRole("switch", { name: "Launch at login" });
  expect(screen.getByRole("combobox", { name: "Language" }).textContent).toBeTruthy();
  expect(button("Check for updates").tagName).toBe("BUTTON");
  expect(screen.getByLabelText("Personal access token").tagName).toBe("INPUT");
  expect(button("Export").tagName).toBe("BUTTON");
  const email = screen.getByLabelText("ACME email");
  fireEvent.change(email, { target: { value: "invalid" } });
  fireEvent.blur(email);
  await screen.findByText("Please enter a valid email address.");
  fireEvent.change(email, { target: { value: "sample@example.org" } });
  fireEvent.blur(email);
  await screen.findByText("Failed to save");
  await act(async () => {
    client.setQueryData(settingsKeys.all, { ...SETTINGS, onboardingCompleted: false });
  });
  fireEvent.click(await screen.findByRole("button", { name: /^Yes/ }));
  fireEvent.click(await screen.findByRole("button", { name: "Back" }));
  await screen.findByRole("button", { name: /^Yes/ });
});
const redis: ServiceVersionInfo = {
  ...MARIADB,
  id: "redis-7",
  serviceType: "redis",
  category: "cache",
  displayName: "Redis",
  major: "7",
  minor: "7.2",
  latestMinor: "7.2",
  port: 6379,
};
for (const [title, service] of [
  ["Databases", MARIADB],
  ["Caches", redis],
] as const) {
  test(
    title + " routes open service controls and forget the delete-data option after cancellation",
    async () => {
      const { client, router, calls } = await mount({
        handlers: { getServiceLogs: () => ["demo service"], clearServiceLogs: () => {} },
      });
      await go(title);
      fireEvent.click(button(title === "Caches" ? "Add Cache" : "Add Database"));
      await closeDialog("Close");
      const credentials: ServiceCredentials = { envString: "DEMO=example", envVars: [] };
      await act(async () => {
        client.setQueryData(datastoreKeys.credentials(service.id), credentials);
        client.setQueryData(
          title === "Caches" ? datastoreKeys.caches() : datastoreKeys.databases(),
          [service],
        );
      });
      fireEvent.click(await screen.findByRole("button", { name: "Add" }));
      await closeDialog("Close");
      const name = service.displayName + " " + service.major;
      fireEvent.click(button("Open " + name));
      await screen.findByRole("heading", { level: 1, name });
      expect(router.state.location.pathname).toBe("/" + title.toLowerCase() + "/" + service.id);
      await screen.findByText("demo service");
      fireEvent.click(button("Clear logs"));
      await waitFor(() => expect(sent(calls, "clearServiceLogs")).toHaveLength(1));
      fireEvent.click(button("Environment Variables"));
      await screen.findByText("DEMO=example");
      await closeDialog("Close");
      fireEvent.click(button("Configuration"));
      await screen.findByDisplayValue(String(service.port));
      await closeDialog();
      const toggle = () => screen.getByRole("checkbox", { name: "Also delete all data" });
      fireEvent.click(button("Remove"));
      fireEvent.click(toggle());
      expect(toggle().getAttribute("aria-checked")).toBe("true");
      await closeDialog();
      fireEvent.click(button("Remove"));
      expect(toggle().getAttribute("aria-checked")).toBe("false");
      await closeDialog();
      expect(sent(calls, "removeService")).toHaveLength(0);
    },
  );
}
test("project list actions start, open and stop just the chosen project without reading logs", async () => {
  const requests: Array<[string, unknown]> = [];
  let running = false;
  const { client, calls } = await mount({
    handlers: {
      getAllTunnelStatuses: () => ({}),
      startProjectProcesses: (args) => {
        requests.push(["startProjectProcesses", args]);
        running = true;
        return null;
      },
      stopProjectProcesses: (args) => {
        requests.push(["stopProjectProcesses", args]);
        running = false;
        return null;
      },
      projectActivity: () =>
        running ? { [project.id]: { compiled: { state: "running" }, ports: {} } } : {},
    },
    plugins: { "plugin:opener|open_url": ({ url }) => void requests.push(["openUrl", url]) },
  });
  const local: Project = { ...project, server: "laravel-go" };
  const longName = "another-project-with-a-very-long-name-to-test-the-list";
  await act(async () => {
    client.setQueryData(projectKeys.list(), [
      local,
      { ...local, id: "another", name: longName, local_url: "https://another.dev.localhost" },
    ]);
    client.setQueryData(projectKeys.activity(), {});
  });
  fireEvent.click(await screen.findByRole("button", { name: "Start app" }));
  fireEvent.click(await screen.findByRole("button", { name: "Open site app" }));
  await waitFor(() => expect(requests.some(([cmd]) => cmd === "openUrl")).toBe(true));
  fireEvent.click(button("Stop app"));
  await screen.findByRole("button", { name: "Start app" });
  expect(button("Start " + longName).hasAttribute("disabled")).toBe(false);
  expect(requests).toEqual([
    ["startProjectProcesses", { id: project.id, name: null }],
    ["openUrl", project.local_url],
    ["stopProjectProcesses", { id: project.id, name: null }],
  ]);
  expect(sent(calls, "listHttpSites")).toHaveLength(0);
});

test("project and production links stay reachable while processes start, run and stop", async () => {
  const { client } = await mount({ handlers: { getAllTunnelStatuses: () => ({}) } });
  const local: Project = { ...project, server: "laravel-rust" };
  await act(async () => {
    client.setQueryData(projectKeys.list(), [local]);
    client.setQueryData(projectKeys.activity(), {
      [project.id]: { compiled: { state: "starting" }, ports: {} },
    });
  });
  const link = await screen.findByRole("link", { name: /app.dev.localhost/ });
  const development = await screen.findByRole("link", { name: /Development.*Starting/ });
  const production = screen.getByRole("link", { name: /Production.*No server linked/ });
  expect(development.getAttribute("href")).toBe(`/projects/${project.id}?space=development`);
  expect(production.getAttribute("href")).toBe(`/projects/${project.id}?space=production`);
  expect(button("Open site app").hasAttribute("disabled")).toBe(true);
  await act(async () => {
    client.setQueryData(projectKeys.activity(), {
      [project.id]: { compiled: { state: "running" }, ports: {} },
    });
    client.setQueryData(tunnelKeys.statuses(), {
      [project.id]: { status: "running", url: "https://preview.example.org" },
    });
  });
  await waitFor(() => expect(development.textContent?.includes("Running")).toBe(true));
  await within(link).findByText("Shared");
  expect(development.textContent).not.toContain("Shared");
  expect(button("Open site app").hasAttribute("disabled")).toBe(false);
  await act(async () => {
    client.setQueryData(projectKeys.activity(), {});
  });
  await waitFor(() => expect(development.textContent?.includes("Stopped")).toBe(true));
  expect(link.textContent).toContain("Shared");
  expect(link.textContent).toContain(project.local_url);
  expect(link.getAttribute("href")).toBe(`/projects/${project.id}`);
  expect(production.isConnected).toBe(true);
});

const servingPhp: PhpVersion = {
  version: "8.4",
  short: "84",
  is_default: true,
  is_installed: true,
  fpm_status: "running",
  installed_patch: "8.4.17",
  latest_patch: "8.4.17",
  update_available: false,
};
test("a local project opens from its row and exposes only the current tunnel link", async () => {
  const stopped = Promise.withResolvers<null>();
  const proxy = Promise.withResolvers<string>();
  const opened: string[] = [];
  const revealed: string[][] = [];
  const { client, router, calls } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      detectInstalledIdes: () => editors,
      startQuickTunnel: () => proxy.promise,
      stopQuickTunnel: () => stopped.promise,
    },
    plugins: {
      "plugin:opener|open_url": ({ url }) => void opened.push(url),
      "plugin:opener|reveal_item_in_dir": ({ paths }) => void revealed.push(paths),
    },
  });
  const editors: IdeInfo[] = [
    { id: "vscode", displayName: "Code" },
    { id: "cursor", displayName: "Cursor" },
  ];
  const local = { ...project, sharing_password: "fake" };
  await act(async () => {
    client.setQueryData(projectKeys.list(), [local]);
    client.setQueryData(projectKeys.detail(local.id), local);
    client.setQueryData(ideKeys.installed(), editors);
    client.setQueryData(phpKeys.versions(), [servingPhp]);
    client.setQueryData(tunnelKeys.assets(local.id), false);
    client.setQueryData(tunnelKeys.statuses(), {});
  });
  await screen.findByText(local.local_url);
  await go(/app.dev.localhost/, local.name);
  expect(router.state.location.pathname).toBe("/projects/project");
  fireEvent.click(button("Show folder"));
  fireEvent.click(screen.getByTitle(local.local_url));
  expect(revealed).toEqual([[local.path]]);
  expect(opened).toEqual([local.local_url]);
  fireEvent.click(button("Share"));
  const popup = within(await screen.findByRole("dialog"));
  expect(popup.getByText("Password settings are saved for this project.")).toBeTruthy();
  expect(button("Copy password").title).toBe("Copy password");
  expect(button("Renew password").title).toBe("Renew password");
  fireEvent.click(button("Copy password"));
  await waitFor(() => expect(screen.queryByText("Copied!") !== null).toBe(true));
  expect(await navigator.clipboard.readText()).toBe("fake");
  fireEvent.click(popup.getByRole("button", { name: "Share" }));
  await screen.findByText("Starting tunnel…");
  const active: TunnelState = { status: "running", url: "https://preview.example.org" };
  await act(async () => {
    client.setQueryData(tunnelKeys.statuses(), { [local.id]: active });
  });
  fireEvent.click(screen.getByRole("radio", { name: /Production/ }));
  await screen.findByRole("radio", { name: /Production/, checked: true });
  fireEvent.click(screen.getByRole("radio", { name: /Development/ }));
  await screen.findByText("Starting tunnel…");
  expect(screen.queryByTitle(active.url)).toBeNull();
  expect(screen.queryByText("Copy with password")).toBeNull();
  expect(screen.queryByRole("radio", { name: /Shared/ })).toBeNull();
  proxy.resolve(active.url);
  await screen.findByTitle(active.url);
  await screen.findByRole("radio", { name: /Running.*Shared/ });
  fireEvent.click(screen.getByTitle(active.url));
  expect(button("Copy public link").title).toBe("Copy public link");
  fireEvent.click(button("Copy public link"));
  await waitFor(async () => expect(await navigator.clipboard.readText()).toBe(active.url));
  expect(opened).toEqual([local.local_url, active.url]);
  client.setQueryData(phpKeys.versions(), [{ ...servingPhp, fpm_status: "stopped" }]);
  await screen.findByRole("radio", { name: /Stopped.*Shared/ });
  await screen.findByText("Shared · server stopped");
  expect(button("Copy with password").hasAttribute("disabled")).toBe(true);
  expect(button("Copy password").hasAttribute("disabled")).toBe(true);
  expect(button("Stop sharing").hasAttribute("disabled")).toBe(false);
  client.setQueryData(phpKeys.versions(), [servingPhp]);
  await screen.findByRole("radio", { name: /Running.*Shared/ });
  expect(button("Copy with password").hasAttribute("disabled")).toBe(false);
  fireEvent.click(button("Stop sharing"));
  await screen.findByText("Stopping sharing…");
  expect(screen.queryByTitle(active.url) === null).toBe(true);
  expect(sent(calls, "startQuickTunnel")).toEqual([{ projectId: project.id, build: false }]);
  expect(sent(calls, "stopQuickTunnel")).toEqual([{ projectId: project.id }]);
  stopped.resolve(null);
  await screen.findByRole("button", { name: "Share" });
});

test("project preferences, PHP, sharing and mode changes use the project that was opened", async () => {
  const local = { ...project, sharing_password: "fake" };
  const { client, calls } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      getProject: () => local,
      acknowledgeProjectModeNotice: () => local,
      getModeStatus: () => modeStatus([]),
      listPhpVersions: () => [servingPhp],
      planNativeSwitch: () => EMPTY_NATIVE_PLAN,
      setProjectMode: () => null,
      updateProject: () => ({ ...local, php_version: "8.4" }),
      detectInstalledIdes: () => editors,
      updateSettings: () => ({ ...SETTINGS, preferredIde: "vscode" }),
      openInIde: () => null,
      setSharingPassword: () => null,
    },
  });
  const editors: IdeInfo[] = [
    { id: "vscode", displayName: "Code" },
    { id: "cursor", displayName: "Cursor" },
  ];
  await act(async () => {
    client.setQueryData(projectKeys.list(), [local]);
    client.setQueryData(projectKeys.detail(local.id), local);
    client.setQueryData(ideKeys.installed(), editors);

    client.setQueryData(phpKeys.versions(), [servingPhp]);
    client.setQueryData(tunnelKeys.assets(local.id), false);
    client.setQueryData(tunnelKeys.statuses(), {});
  });
  await screen.findByText(local.local_url);
  await go(/app.dev.localhost/, local.name);
  await chooseOption("PHP", /8.4/);
  await chooseOption("PHP", /Default/);
  expect(sent(calls, "updateProject")).toContainEqual({ id: local.id, phpVersion: "8.4" });
  expect(sent(calls, "updateProject")).toContainEqual({ id: local.id, phpVersion: "default" });
  const editorMenu = button("Open in Editor");
  editorMenu.focus();
  fireEvent.keyDown(editorMenu, { key: "ArrowDown" });
  fireEvent.click(await screen.findByRole("menuitem", { name: "Code" }));
  const shortcut = await screen.findByRole("button", { name: "Open in Code" });
  expect(button("Open in Editor") === editorMenu).toBe(true);
  await waitFor(() => expect(document.activeElement === editorMenu).toBe(true));
  fireEvent.click(shortcut);
  await waitFor(() => expect(sent(calls, "openInIde")).toHaveLength(2));
  fireEvent.keyDown(button("Open in Editor"), { key: "ArrowDown" });
  fireEvent.click(await screen.findByRole("menuitem", { name: "Cursor" }));
  await waitFor(() =>
    expect(sent(calls, "openInIde")).toContainEqual({ ide: "cursor", path: local.path }),
  );
  fireEvent.click(button("Share"));
  const popover = await screen.findByRole("dialog");
  fireEvent.click(button("Renew password"));
  await waitFor(() =>
    expect(sent(calls, "setSharingPassword")).toContainEqual({
      projectId: project.id,
      enabled: true,
    }),
  );
  const toggle = screen.getByRole("switch", { name: "Password" });
  await waitFor(() => expect(toggle.hasAttribute("disabled")).toBe(false));
  fireEvent.click(toggle);
  await waitFor(() =>
    expect(sent(calls, "setSharingPassword")).toContainEqual({
      projectId: project.id,
      enabled: false,
    }),
  );
  fireEvent.keyDown(popover, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  fireEvent.click(button("Native"));
  await chooseOption("Local mode", /Container/);
  const silence = await screen.findByRole("checkbox", {
    name: "Do not show this again for any project",
  });
  fireEvent.click(silence);
  expect(silence.getAttribute("aria-checked")).toBe("true");
  fireEvent.click(button("Cancel"));
  await waitFor(() =>
    expect(
      screen.queryByRole("checkbox", { name: "Do not show this again for any project" }) === null,
    ).toBe(true),
  );
  await chooseOption("Local mode", /Container/);
  expect(
    screen
      .getByRole("checkbox", { name: "Do not show this again for any project" })
      .getAttribute("aria-checked"),
  ).toBe("false");
  fireEvent.click(button("Switch to Container mode"));
  await waitFor(() =>
    expect(sent(calls, "setProjectMode")).toContainEqual({
      projectId: project.id,
      mode: "container",
      planAccepted: false,
    }),
  );
  expect(sent(calls, "updateSettings")).toHaveLength(2);
});

test("PHP refresh, shell notice, removal cancellation and configuration keep the intended version", async () => {
  const php: PhpVersion = {
    version: "8.4",
    short: "84",
    is_default: true,
    is_installed: true,
    fpm_status: "stopped",
    installed_patch: "8.4.17",
    latest_patch: "8.4.17",
    update_available: false,
  };
  const other: PhpVersion = {
    ...php,
    version: "8.3",
    short: "83",
    is_default: false,
    installed_patch: "8.3.29",
    latest_patch: "8.3.29",
  };
  let versions = [php];
  const ofFirstVersion = (name: string) => screen.getAllByRole("button", { name })[0]!;
  const warning: ShellWarning = {
    path: null,
    line: "/demo/bin",
    reason: { kind: "uncoveredShell", shell: "demo" },
  };
  const config: PhpConfig = { uploadMaxFilesize: 32, memoryLimit: 128 };
  let reads = 0,
    writes = 0,
    dismissed = false;
  const { calls } = await mount({
    handlers: {
      getComposerInfo: () => composer,
      updateComposer: () => null,
      getShellWarnings: () => (dismissed ? [] : [warning]),
      dismissUncoveredShell: () => {
        dismissed = true;
        return null;
      },
      listPhpVersions: () => versions,
      openPhpConfigDir: () => null,
      getPhpConfig: () => {
        if (++reads === 1) throw new Error("config unavailable");
        return config;
      },
      updatePhpConfig: () => {
        if (++writes === 1) throw new Error("write refused");
        return null;
      },
    },
  });
  await go("PHP");
  await screen.findByText("No PHP versions available.");
  fireEvent.click(await screen.findByRole("button", { name: "Done" }));
  await waitFor(() => expect(screen.queryByText("/demo/bin") === null).toBe(true));
  expect(dismissed).toBe(true);
  fireEvent.click(await screen.findByRole("button", { name: "Update" }));
  await waitFor(() => expect(sent(calls, "updateComposer")).toHaveLength(1));
  fireEvent.click(button("Refresh"));
  await screen.findByText("8.4");
  expect(screen.queryByRole("button", { name: "Remove" }) === null).toBe(true);
  versions = [php, other];
  fireEvent.click(button("Refresh"));
  await screen.findByText("8.3");
  fireEvent.click(ofFirstVersion("Remove"));
  await screen.findByText("Remove PHP version");
  await closeDialog();
  expect(sent(calls, "removePhpVersion")).toHaveLength(0);
  fireEvent.click(ofFirstVersion("Settings"));
  await screen.findByText("config unavailable");
  fireEvent.click(ofFirstVersion("Settings"));
  await screen.findByText("PHP 8.4 Configuration");
  fireEvent.click(button("Open Config Folder"));
  await waitFor(() => expect(sent(calls, "openPhpConfigDir")).toHaveLength(1));
  await closeDialog();
  fireEvent.click(ofFirstVersion("Settings"));
  const upload = await screen.findByLabelText("Max Upload Size (MB)");
  const memory = screen.getByLabelText("Memory Limit (MB)");
  for (const value of ["0", "8193", "1.5", "1e3"]) {
    fireEvent.change(upload, { target: { value } });
    fireEvent.blur(upload);
    expect(button("Save").hasAttribute("disabled")).toBe(true);
  }
  fireEvent.change(upload, { target: { value: "128" } });
  fireEvent.change(memory, { target: { value: "512" } });
  fireEvent.click(button("Save"));
  await screen.findByText("write refused");
  fireEvent.click(button("Save"));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  const params = { version: "8.4", config: { uploadMaxFilesize: 128, memoryLimit: 512 } };
  expect(sent(calls, "updatePhpConfig")).toEqual([params, params]);
});
test("JavaScript page handles a missing tool and exposes per-version choices after refresh", async () => {
  const env: VpEnvList = {
    node: [
      { version: "22.1.0", default: true },
      { version: "20.1.0", default: false },
    ],
    package_managers: { npm: [], pnpm: [], bun: [], yarn: [] },
  };
  let ready = false;
  let offline = false;
  const { client, calls } = await mount({
    handlers: {
      checkVpUpdate: () => ({ latest_version: null, update_available: false }),
      vpEnvListRemote: () => {
        if (offline) throw new Error("offline");
        return { node: [], package_managers: { npm: [], pnpm: [], bun: [], yarn: [] } };
      },
      installVp: () => {
        throw new Error("install refused");
      },
      getVpStatus: () => (ready ? { Ready: { version: "1.0.0" } } : "Missing"),
      vpEnvList: () => env,
      vpEnvDefault: () => null,
      vpEnvUnsetDefault: () => null,
    },
  });
  await go("JavaScript");
  await screen.findByText("Vite+ not installed");
  fireEvent.click(button("Install"));
  await waitFor(() => expect(sent(calls, "installVp")).toHaveLength(1));
  await screen.findByText("install refused");
  ready = true;
  fireEvent.click(button("Refresh"));
  await screen.findByText("22.1.0");
  expect(screen.queryByText("install refused") === null).toBe(true);
  const remove = screen.getAllByRole("button", { name: "Remove" });
  fireEvent.click(remove[0]);
  await screen.findByText("Remove Vite+");
  await closeDialog();
  fireEvent.click(remove[1]);
  await screen.findByText(/Remove Node.* version/);
  await closeDialog();
  fireEvent.click(button("Set as default"));
  await waitFor(() => expect(sent(calls, "vpEnvDefault")).toHaveLength(1));
  await waitFor(() => expect(button("Clear default").hasAttribute("disabled")).toBe(false));
  fireEvent.click(button("Clear default"));
  await waitFor(() => expect(sent(calls, "vpEnvUnsetDefault")).toHaveLength(1));
  fireEvent.click(screen.getByRole("tab", { name: /npm/i }));
  await screen.findByText("No versions available.");
  offline = true;
  await act(async () => {
    await client.invalidateQueries({ queryKey: vpKeys.envListRemote() });
  });
  await screen.findByText("Could not load the version catalog.");
  expect(client.getQueryData(vpKeys.status())).toEqual({ Ready: { version: "1.0.0" } });
});
test("container dashboard and project logs follow their selected unit and a native return needs consent", async () => {
  const services = [catalogUnit("fadogen-network.service"), ...fullProject()];
  const status = modeStatus(services);
  const local: Project = {
    ...project,
    mode: "container",
    container_port: 8080,
    container_born_on: true,
  };
  const pod: ProjectPodState = {
    identity: IDENTITY,
    switchedOn: true,
    copyDue: { database: true, cache: false },
    carriesSchemaDump: false,
  };
  const { client, calls } = await mount({
    handlers: {
      projectActivity: () => ({}),
      detectInstalledIdes: () => [],
      getAllTunnelStatuses: () => ({}),
      getCaddyLogs: () => [],
      getModeStatus: () => status,
      getProjectContainerState: () => pod,
      setProjectContainerState: () => null,
      copyProjectDataIntoPod: () => null,
      planNativeSwitch: () => ({ ...EMPTY_NATIVE_PLAN, phpInstall: "8.4" }),
      getUnitLogs: ({ service }) => ["sample unit", service],
      reconcileContainers: () => null,
    },
  });
  await act(async () => {
    client.setQueryData(modeKeys.status(), status);
    client.setQueryData(modeKeys.projectContainerState(local.id), pod);
    client.setQueryData(projectKeys.list(), [local]);
    client.setQueryData(projectKeys.detail(local.id), local);
  });
  await go("Dashboard");
  await screen.findByText("Version 6.0.2");
  for (const name of ["Podman", "fadogen-network"]) {
    expect(
      screen.getByText(name).parentElement?.previousElementSibling?.getAttribute("data-tone"),
    ).toBe("active");
  }
  const logs = () => screen.getAllByRole("button", { name: "Logs" });
  fireEvent.click(logs().at(-1)!);
  await screen.findByText("fadogen-network Logs");
  await screen.findByText("sample unit");
  fireEvent.click(button("Reconcile the containers"));
  await waitFor(() => expect(sent(calls, "reconcileContainers")).toHaveLength(1));
  await go("Projects");
  fireEvent.click(button("Manage Directories"));
  await closeDialog("Close");
  await go(/app.dev.localhost/, local.name);
  const tabs = screen.getAllByRole("tab");
  expect(tabs.length).toBe(4);
  expect(tabs.every((tab) => tab.textContent?.includes("Running"))).toBe(true);
  fireEvent.click(screen.getByRole("tab", { name: /Pod/ }));
  await screen.findByText("fadogen-app-pod.service");
  fireEvent.click(screen.getByRole("tab", { name: /PHP/ }));
  await screen.findByText("fadogen-app-php.service");
  expect(screen.queryByText("fadogen-app-pod.service") === null).toBe(true);
  fireEvent.click(button("Pod"));
  fireEvent.click(button("Copy now"));
  await waitFor(() => expect(sent(calls, "copyProjectDataIntoPod")).toHaveLength(1));
  const toggle = screen.getByRole("switch", { name: "Pod" });
  await waitFor(() => expect(toggle.hasAttribute("disabled")).toBe(false));
  fireEvent.click(toggle);
  await waitFor(() =>
    expect(sent(calls, "setProjectContainerState")).toEqual([
      { projectId: project.id, enabled: false },
    ]),
  );
  await closeDialog("Close");
  fireEvent.click(button("Container"));
  await chooseOption("Local mode", /Native/);
  await screen.findByText("Install and switch");
  fireEvent.click(button("Cancel"));
  await waitFor(() => expect(screen.queryByText("Install and switch") === null).toBe(true));
  expect(sent(calls, "setProjectMode")).toHaveLength(0);
});
test("a server waiting for its IP only displays provisioning information to members", async () => {
  const waiting: Server = { ...server, managedUsername: null, status: "waiting_for_ip", ip: "" };
  const { client } = await mount();
  await act(async () => {
    client.setQueryData(teamKeys.currentTeam(), { ...team, role: "member" });
    client.setQueryData(serverKeys.list(), [waiting]);
  });
  await go("Servers");
  await go(/srv/, server.name);
  await screen.findByText("Waiting for the provider to assign an IP address...");
  expect(screen.queryByTitle("Delete server") === null).toBe(true);
});
test("missing PHP and project name display validation errors and the installation link goes to PHP", async () => {
  const { router } = await mount({
    handlers: {
      getNativeBuilds: () => MACOS_BUILDS,
      getComposerInfo: () => composer,
      getShellWarnings: () => [],
    },
  });
  await go("New Project");
  fireEvent.click(button("Create"));
  await waitFor(() =>
    expect(document.getElementById("project-name-error")?.textContent?.length ?? 0).toBeGreaterThan(
      0,
    ),
  );
  expect(document.getElementById("php-version-error")?.textContent?.length ?? 0).toBeGreaterThan(0);
  await go("Install PHP", "PHP");
  expect(router.state.location.pathname).toBe("/php");
});
test("a database refresh and update stay on the list, a failed start can be dismissed on its page", async () => {
  const db: ServiceVersionInfo = {
    ...MARIADB,
    support: { state: "deprecated", updatesEndOn: "2027-01-01" },
  };
  const { client, calls } = await mount({
    handlers: {
      listDatabases: () => [db],
      updateService: () => db,
      getServiceLogs: () => [],
      startService: () => {
        throw new Error("start refused");
      },
      clearDatastoreStartupError: () => null,
      getDatastoreStartupErrors: () => ({}),
    },
  });
  await go("Databases");
  fireEvent.click(button("Refresh"));
  await screen.findByText("MariaDB 11");
  fireEvent.click(button("Update"));
  await waitFor(() => expect(sent(calls, "updateService")).toHaveLength(1));
  const store = useServiceOpsStore.getState();
  await act(async () => {
    client.setQueryData(datastoreKeys.databases(), [{ ...db, status: "downloading" }]);
    store.setDownloadProgress(db.id, {
      version: "11",
      bytesDownloaded: 21,
      totalBytes: 100,
      percentage: 21,
    });
  });
  await screen.findByRole("progressbar");
  fireEvent.click(button("Open MariaDB 11"));
  await screen.findByText("Installation in Progress");
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("21");
  await act(async () => {
    store.clearDownloadProgress(db.id);
    client.setQueryData(datastoreKeys.databases(), [db]);
  });
  await screen.findByRole("note");
  fireEvent.click(button("Start"));
  await screen.findByText("start refused");
  fireEvent.click(button("Close"));
  await waitFor(() => expect(screen.queryByText("start refused") === null).toBe(true));
});
test("editor discovery retries and Octane uses the active project's id", async () => {
  const response = Promise.withResolvers<never>();
  let scans = 0;
  const { client, calls } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      getAllTunnelStatuses: () => ({}),
      detectInstalledIdes: () => (++scans === 1 ? response.promise : []),
      getNativeOctaneState: () => ({ state: "stopped" }),
      setProjectOctane: () => ({ ...project, octane: true }),
    },
  });
  await act(async () => {
    client.setQueryData(projectKeys.list(), [project]);
    client.setQueryData(projectKeys.detail(project.id), project);
  });
  await screen.findByText(project.local_url);
  await go(/app.dev.localhost/, project.name);
  await screen.findByText("Loading...");
  response.reject(new Error("offline"));
  fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
  await screen.findByText("No editor found");
  expect(scans).toBe(2);
  fireEvent.click(button("No Octane"));
  fireEvent.click(await screen.findByRole("switch", { name: "Laravel Octane" }));
  await waitFor(() =>
    expect(sent(calls, "setProjectOctane")).toEqual([{ id: project.id, octane: true }]),
  );
});
test("a rejected team selection restores the original team", async () => {
  const pending = Promise.withResolvers<never>();
  const other = { ...team, id: "b", name: "Other team" };
  const { client, calls } = await mount({
    additionalTeams: [other],
    handlers: { selectTeam: () => pending.promise, resolveCurrentTeam: () => team },
  });

  fireEvent.keyDown(button(/My team/), { key: "ArrowDown" });
  fireEvent.click(await screen.findByRole("menuitem", { name: /Other team/ }));
  await screen.findByRole("button", { name: /Other team/ });
  expect(sent(calls, "selectTeam")).toEqual([{ id: other.id }]);
  pending.reject(new Error("refused"));
  await screen.findByRole("button", { name: /My team/ });
  expect(client.getQueryData(teamKeys.currentTeam())).toEqual(team);
});

test.each([
  ["php", null, true],
  ["custom", null, true],
  ["custom", 3000, false],
  ["laravel-go", null, false],
  ["laravel-rust", null, false],
] as const)("the PHP version of a %s project on port %p shows: %p", async (kind, port, shown) => {
  const local: Project = { ...project, server: kind, manual_port: port };
  const { client } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      detectInstalledIdes: () => [],
      projectProxyNotice: () => null,
    },
  });
  await act(async () => {
    client.setQueryData(projectKeys.list(), [local]);
    client.setQueryData(projectKeys.detail(local.id), local);
    client.setQueryData(tunnelKeys.statuses(), {});
  });
  await screen.findByText(local.local_url);
  await go(/app.dev.localhost/, local.name);
  await screen.findByRole("button", { name: "Share" });
  expect(screen.queryByRole("combobox", { name: "PHP" }) !== null).toBe(shown);
  expect(screen.queryByRole("button", { name: "No Octane" }) !== null).toBe(shown);
});

test("the project toolbar opens production for the selected project and team", async () => {
  const { client } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      detectInstalledIdes: () => [],
      getAllTunnelStatuses: () => ({}),
      listHttpSites: () => [deployed],
    },
  });
  client.setQueryData(teamKeys.currentTeam(), {
    ...team,
    servers: [server],
    deploymentSites: [linked],
  });
  client.setQueryData(projectKeys.list(), [project]);
  client.setQueryData(projectKeys.detail(project.id), project);
  await screen.findByText(project.local_url);
  await go(/app.dev.localhost/, project.name);
  fireEvent.click(screen.getByRole("radio", { name: /Production/ }));
  await screen.findByTitle(deployed.image);
  screen.getByText(linked.configuration.domain);
  screen.getByRole("button", { name: "Generate workflow" });
  fireEvent.click(screen.getByRole("radio", { name: /Development/ }));
  await screen.findByTitle(project.local_url);
  expect(screen.queryByTitle(deployed.image)).toBeNull();
});

test("a watched project that disappears while open loses its controls", async () => {
  const local: Project = { ...project, server: "laravel-rust" };
  const { client, calls } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      detectInstalledIdes: () => [],
      getAllTunnelStatuses: () => ({}),
      projectProxyNotice: () => null,
      getProject: () => {
        throw {
          kind: "projectNotFound",
          message: "Project not found: {{id}}",
          args: { id: local.id },
        };
      },
    },
  });
  client.removeQueries({ queryKey: phpKeys.versions() });
  client.setQueryData(projectKeys.list(), [local]);
  client.setQueryData(projectKeys.detail(local.id), local);
  await screen.findByText(local.local_url);
  await go(/app.dev.localhost/, local.name);
  await screen.findByRole("button", { name: "Start" });
  expect(sent(calls, "listPhpVersions")).toHaveLength(0);
  await client.invalidateQueries({ queryKey: projectKeys.detail(local.id) });
  await screen.findByText("Project Not Found");
  expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
  fireEvent.click(within(screen.getByRole("main")).getByRole("link", { name: "Projects" }));
  await screen.findByText(local.local_url);
});

test("a failed PHP lookup can be retried inside the workspace", async () => {
  let failed = true;
  const { client } = await mount({
    handlers: {
      ...workspace,
      projectActivity: () => ({}),
      detectInstalledIdes: () => [],
      getAllTunnelStatuses: () => ({}),
      listPhpVersions: () => {
        if (failed) throw new Error("offline");
        return [servingPhp];
      },
    },
  });
  client.removeQueries({ queryKey: phpKeys.versions() });
  client.setQueryData(projectKeys.detail(project.id), project);
  client.setQueryData(projectKeys.list(), [project]);
  await screen.findByText(project.local_url);
  await go(/app.dev.localhost/, project.name);
  const retry = await screen.findByRole("button", { name: "Retry" });
  expect(button("Open site").hasAttribute("disabled")).toBe(true);
  failed = false;
  fireEvent.click(retry);
  await screen.findByRole("combobox", { name: "PHP" });
  await waitFor(() => expect(button("Open site").hasAttribute("disabled")).toBe(false));
});

test("the project filter reveals unrecognized folders and keeps their place across Back", async () => {
  const folder = {
    ...project,
    id: "notes",
    server: "custom" as const,
    watched_directory_id: "sites",
    name: "Notes",
    path: "/work/Notes",
    local_url: "https://notes.dev.localhost",
    unrecognized: true,
  };
  const { client } = await mount({
    handlers: {
      ...workspace,
      detectInstalledIdes: () => [],
      projectActivity: () => ({}),
      getAllTunnelStatuses: () => ({}),
    },
  });
  client.setQueryData(projectKeys.list(), [folder, project]);
  client.setQueryData(projectKeys.detail(folder.id), folder);
  await screen.findByText(project.local_url);
  const toggle = () => screen.getByRole("switch", { name: "Show unrecognized folders" });
  expect(screen.queryByText(folder.path) === null).toBe(true);
  expect(toggle().getAttribute("aria-checked")).toBe("false");
  fireEvent.click(toggle());
  await screen.findByText(folder.path);
  expect(screen.getByText(project.local_url)).toBeTruthy();
  expect(screen.queryByText(folder.local_url) === null).toBe(true);
  const row = screen.getByText("Unrecognized folder").closest("li")!;
  expect(row.dataset.project).toBe(folder.id);
  expect(within(row).queryAllByRole("button")).toHaveLength(0);
  expect(within(row).getByRole("link").dataset.target).toBe("project");
  await go(/Notes .*Unrecognized folder Details/, folder.name);
  fireEvent.click(button("Back"));
  await screen.findByText(folder.path);
  expect(toggle().getAttribute("aria-checked")).toBe("true");
  expect(
    document.activeElement ===
      screen.getByRole("link", { name: /Notes .*Unrecognized folder Details/ }),
  ).toBe(true);
  fireEvent.click(toggle());
  await waitFor(() => expect(screen.queryByText(folder.path) === null).toBe(true));
  expect(screen.getByText(project.local_url)).toBeTruthy();
});

test("a watched folder appears when a marker arrives and the filter handles an empty result", async () => {
  const { client } = await mount({
    handlers: { projectActivity: () => ({}), getAllTunnelStatuses: () => ({}) },
  });
  const folder = {
    ...project,
    watched_directory_id: "sites",
    server: "custom" as const,
    unrecognized: true,
  };
  expect(screen.queryByRole("switch", { name: "Show unrecognized folders" }) === null).toBe(true);
  client.setQueryData(projectKeys.list(), [folder]);
  await screen.findByText("No projects detected");
  expect(screen.queryByText(project.local_url) === null).toBe(true);
  client.setQueryData(projectKeys.list(), [{ ...folder, unrecognized: false }]);
  await screen.findByText(project.local_url);
  expect(screen.queryByRole("switch", { name: "Show unrecognized folders" }) === null).toBe(true);
  client.setQueryData(projectKeys.list(), [folder]);
  await screen.findByText("No projects detected");
  fireEvent.click(screen.getByRole("switch", { name: "Show unrecognized folders" }));
  await screen.findByText(project.path);
  expect(screen.queryByText(project.local_url) === null).toBe(true);
});
