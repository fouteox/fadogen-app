import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import {
  createMemoryHistory,
  createRootRoute,
  createRouter,
  RouterContextProvider,
} from "@tanstack/react-router";
import { mockCommands, type NativeOctaneState, type ProjectPodState } from "@/bindings";
import type { PhpVersion, Project } from "@/types";
import { ProjectRow } from "./project-row";
import { modeKeys, phpKeys, projectKeys, tunnelKeys } from "@/lib/query-keys";
import { projectLinks } from "@/lib/project-list";
import { mockPlugins } from "@/test/plugins";
import { project, projectFixture } from "@/test/project";
import { linked } from "@/test/production";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { fullProject, IDENTITY, modeStatus } from "@/test/units";

afterEach(() => {
  cleanup();
  clearMocks();
});

async function mount(
  local: Project,
  setup: (client: ReturnType<typeof testQueryClient>) => void,
  language = "en",
) {
  const { calls } = mockCommands({
    restartNativeOctaneServer: () => ({ state: "running", port: 17011 }),
    startProjectProcesses: () => {
      throw new Error("Missing compiler");
    },
  });
  const client = testQueryClient();
  client.setQueryData(tunnelKeys.statuses(), {});
  setup(client);
  const router = createRouter({ routeTree: createRootRoute(), history: createMemoryHistory() });
  await renderWithProviders(
    <RouterContextProvider router={router}>
      <ul>
        <ProjectRow project={local} links={projectLinks(local.id, [linked])} activityAvailable />
      </ul>
    </RouterContextProvider>,
    { client, language },
  );
  return { calls, client };
}

test("a native PHP site opens directly and never offers to start shared PHP-FPM", async () => {
  const php: PhpVersion = {
    version: "8.5",
    short: "85",
    is_default: true,
    is_installed: true,
    fpm_status: "running",
    installed_patch: null,
    latest_patch: null,
    update_available: false,
  };
  const { client } = await mount(project, (c) => c.setQueryData(phpKeys.versions(), [php]));
  const opened: string[] = [];
  mockPlugins({ "plugin:opener|open_url": ({ url }) => void opened.push(url) });
  const service = screen.getByRole("link", { name: "app · Development PHP" });
  expect(service.getAttribute("href")).toBe("/projects/project?space=development");
  expect(within(service).getByRole("img", { name: "PHP" }).getAttribute("fill")).toBe("#777BB4");
  expect(service.querySelectorAll("svg")).toHaveLength(1);
  expect(service.textContent).not.toContain("PHP-FPM");
  expect(service.classList.contains("text-muted-foreground")).toBe(true);
  expect(service.querySelector(".text-success") === null).toBe(true);

  screen.getByText(linked.configuration.domain);
  fireEvent.click(screen.getByRole("button", { name: "Open site app" }));
  await waitFor(() => expect(opened).toEqual(["https://app.dev.localhost"]));
  client.setQueryData(phpKeys.versions(), [{ ...php, fpm_status: "stopped" }]);
  await screen.findByRole("link", { name: "app · Development PHP Stopped" });
  expect(screen.queryByRole("button", { name: "Start app" }) === null).toBe(true);
});

test("a stopped Octane server uses the restart command instead of project processes", async () => {
  const stopped: NativeOctaneState = { state: "stopped" };
  const { calls } = await mount({ ...project, octane: true }, (c) =>
    c.setQueryData(projectKeys.nativeOctane(project.id), stopped),
  );
  fireEvent.click(screen.getByRole("button", { name: "Start app" }));
  await screen.findByRole("button", { name: "Open site app" });
  const running = screen.getByRole("link", { name: "app · Development PHP Running" });
  expect(running.classList.contains("text-success")).toBe(true);
  expect(calls).toEqual([{ command: "restartNativeOctaneServer", args: { id: project.id } }]);
});

test("a container awaiting data copy keeps the start gesture in the project", async () => {
  const local = projectFixture("container");
  const pod: ProjectPodState = {
    switchedOn: false,
    identity: IDENTITY,
    copyDue: { database: true, cache: false },
    carriesSchemaDump: false,
  };
  const { client } = await mount(local, (c) => {
    c.setQueryData(modeKeys.projectContainerState(local.id), pod);
    c.setQueryData(
      modeKeys.status(),
      modeStatus(fullProject().map((unit) => ({ ...unit, active: false, desiredActive: false }))),
    );
  });
  screen.getByRole("link", { name: "Details app" });
  screen.getByRole("link", { name: "app · Development PHP Stopped" });
  expect(screen.queryByRole("button", { name: "Start app" }) === null).toBe(true);
  client.setQueryData(modeKeys.projectContainerState(local.id), {
    ...pod,
    copyDue: { database: false, cache: false },
  });
  await screen.findByRole("button", { name: "Start app" });
});

test("project setup errors stay with the failing row", async () => {
  await mount({ ...project, server: "laravel-rust" }, () => {});
  fireEvent.click(screen.getByRole("button", { name: "Start app" }));
  await screen.findByText("Missing compiler");
  expect(document.activeElement?.getAttribute("href")).toBe("/projects/project?space=development");
});

test.each([
  ["laravel-rust", "Rust", "#000000"],
  ["laravel-go", "Go", "#00ADD8"],
  ["custom", "Custom", null],
] as const)(
  "%s identifies the project once in its development link",
  async (server, label, fill) => {
    await mount({ ...project, server, manual_port: server === "custom" ? 3000 : null }, () => {});
    const development = screen.getByRole("link", { name: `app · Development ${label} Stopped` });
    expect(development.getAttribute("title")).toBe(`Development · ${label}`);
    const icon = within(development).getByRole("img", { name: label });
    if (fill) expect(icon.getAttribute("fill")).toBe(fill);
    else expect(icon.classList.contains("lucide-code-xml")).toBe(true);
    expect(screen.getAllByRole("img")).toHaveLength(1);
    expect(
      screen.getByRole("link", { name: /app.dev.localhost/ }).querySelector("svg") === null,
    ).toBe(true);
    screen.getByRole("button", { name: "Start app" });
  },
);

test("an unrecognized folder never claims to be PHP when it falls back to FPM", async () => {
  await mount(
    { ...project, server: "custom" },
    (c) => c.setQueryData(phpKeys.versions(), []),
    "fr",
  );
  const link = screen.getByRole("link", { name: /Développement.*Personnalisé/ });
  within(link).getByRole("img", { name: "Personnalisé" });
  expect(link.textContent).not.toContain("PHP");
});
