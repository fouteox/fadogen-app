import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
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

async function mount(local: Project, setup: (client: ReturnType<typeof testQueryClient>) => void) {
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
    { client },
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
  const service = screen.getByRole("link", { name: /Development.*Served by PHP-FPM/ });
  expect(service.classList.contains("text-muted-foreground")).toBe(true);
  expect(service.querySelector(".text-success") === null).toBe(true);
  expect(service.querySelector("svg.lucide-monitor") !== null).toBe(true);
  screen.getByText(linked.configuration.domain);
  fireEvent.click(screen.getByRole("button", { name: "Open site app" }));
  await waitFor(() => expect(opened).toEqual(["https://app.dev.localhost"]));
  client.setQueryData(phpKeys.versions(), [{ ...php, fpm_status: "stopped" }]);
  await screen.findByRole("link", { name: /Development.*Stopped/ });
  expect(screen.queryByRole("button", { name: "Start app" }) === null).toBe(true);
});

test("a stopped Octane server uses the restart command instead of project processes", async () => {
  const stopped: NativeOctaneState = { state: "stopped" };
  const { calls } = await mount({ ...project, octane: true }, (c) =>
    c.setQueryData(projectKeys.nativeOctane(project.id), stopped),
  );
  fireEvent.click(screen.getByRole("button", { name: "Start app" }));
  await screen.findByRole("button", { name: "Open site app" });
  const running = screen.getByRole("link", { name: /Development.*Running/ });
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
