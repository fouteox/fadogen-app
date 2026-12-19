import { afterEach, beforeEach, expect, test } from "bun:test";
import { onlineManager, type QueryClient } from "@tanstack/react-query";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { ToolchainPage } from "@/components/toolchain-page";
import { WatchedDirectoriesDialog } from "@/components/watched-directories-dialog";
import { mockCommands } from "@/bindings";
import { project } from "@/test/project";
import { renderWithProviders } from "@/test/render";
import { withRouter } from "@/test/router";
import {
  useManualProcesses,
  useNativeOctaneState,
  useProcessAction,
  useProject,
  useProjectActivity,
  useProjectProcesses,
  useProjects,
} from "./use-projects";
import { useLocalViteAssets, useStartTunnel, useStopTunnel, useTunnelState } from "./use-tunnels";

let wasOnline: boolean;

beforeEach(() => {
  wasOnline = onlineManager.isOnline();
  onlineManager.setOnline(false);
});

afterEach(() => {
  onlineManager.setOnline(wasOnline);
  clearMocks();
});

async function reconnect(client: QueryClient) {
  expect(client.isMutating()).toBe(0);
  await act(async () => {
    onlineManager.setOnline(true);
    await client.resumePausedMutations();
  });
}

function LocalProjects() {
  const list = useProjects();
  const detail = useProject(project.id);
  const activity = useProjectActivity(true);
  const processes = useProjectProcesses(project.id);
  const manual = useManualProcesses(project.id);
  const octane = useNativeOctaneState(project.id);
  const action = useProcessAction(project.id);
  const ready = [list, detail, activity, processes, manual, octane].every(
    (query) => query.isSuccess,
  );
  return (
    <>
      {ready && <button onClick={() => action.mutate({ start: false, name: null })}>Stop</button>}
      {action.isSuccess && <span>Stopped</span>}
      <button onClick={() => void list.refetch()}>Refresh</button>
      {list.data?.[0]?.name}
    </>
  );
}

test("local projects load offline, refresh after stopping and never replay the stop", async () => {
  let name = "first";
  const backend = mockCommands({
    listProjects: () => [{ ...project, name }],
    getProject: () => project,
    getNativeOctaneState: () => ({ state: "off" }),
    projectActivity: () => ({}),
    projectProcesses: () => [],
    manualProcesses: () => [],
    stopProjectProcesses: () => null,
  });
  const invoked = () => backend.calls.map(({ command }) => command);
  const { client } = await renderWithProviders(<LocalProjects />);
  fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
  await screen.findByText("Stopped");
  const afterStop = invoked().slice(invoked().indexOf("stopProjectProcesses") + 1);
  expect(afterStop).toContain("projectProcesses");
  expect(afterStop).toContain("projectActivity");
  name = "refreshed";
  fireEvent.click(screen.getByText("Refresh"));
  await screen.findByText("refreshed");
  await reconnect(client);
  expect(invoked().filter((command) => command === "stopProjectProcesses")).toHaveLength(1);
});

function Sharing() {
  const assets = useLocalViteAssets(project.id);
  const current = useTunnelState(project.id);
  const stop = useStopTunnel();
  const { start } = useStartTunnel("second");
  const next = useTunnelState("second");
  return (
    <>
      {assets.isSuccess && current.status === "running" && (
        <button onClick={() => stop.mutate(project.id)}>Close</button>
      )}
      {stop.isSuccess && <button onClick={() => start(false)}>Open</button>}
      {next.status === "failed" && <span>Failed</span>}
    </>
  );
}

test("offline sharing can close a link and a failed request never opens one on reconnect", async () => {
  const backend = mockCommands({
    getAllTunnelStatuses: () => ({
      [project.id]: { status: "running", url: "https://preview.example.org" },
    }),
    localViteAssets: () => false,
    stopQuickTunnel: () => null,
    startQuickTunnel: () => {
      throw new Error("offline");
    },
  });
  const { client } = await renderWithProviders(<Sharing />);
  fireEvent.click(await screen.findByText("Close"));
  fireEvent.click(await screen.findByText("Open"));
  await screen.findByText("Failed");
  await reconnect(client);
  const actions = backend.calls
    .map(({ command }) => command)
    .filter((command) => command !== "getAllTunnelStatuses" && command !== "localViteAssets");
  expect(actions).toEqual(["stopQuickTunnel", "startQuickTunnel"]);
});

for (const [language, prepare] of [
  ["rust", "prepareProjectRust"],
  ["go", "prepareProjectGo"],
] as const) {
  test(`${language} checks the compiler offline and reports download failure without replay`, async () => {
    const backend = mockCommands({
      listProjects: () => [{ ...project, server: `laravel-${language}` }],
      getCompiler: () => null,
      [prepare]: () => {
        throw new Error("download failed");
      },
    });
    const { client } = await renderWithProviders(withRouter(<ToolchainPage language={language} />));
    await screen.findByText("No compiler detected");
    fireEvent.click(await screen.findByRole("button", { name: /^Prepare / }));
    await screen.findByRole("alert");
    await waitFor(() => expect(client.isFetching()).toBe(0));
    await reconnect(client);
    const compilerCalls = backend.calls
      .map(({ command }) => command)
      .filter((command) => command !== "listProjects");
    expect(compilerCalls).toEqual(["getCompiler", prepare, "getCompiler"]);
  });
}

test("the project list can add and remove a watched directory offline without replay", async () => {
  const backend = mockCommands({
    listWatchedDirectories: () => [],
    pickAndWatchDirectory: () => ({
      id: "work",
      path: "/work",
      created_at: project.created_at,
    }),
    removeWatchedDirectory: () => null,
  });
  const { client } = await renderWithProviders(
    <WatchedDirectoriesDialog open onOpenChange={() => {}} />,
  );
  await screen.findByText("No watched directories");
  fireEvent.click(screen.getByText("Add Directory"));
  fireEvent.click(await screen.findByRole("button", { name: "Remove Watched Directory /work" }));
  fireEvent.click(await screen.findByRole("button", { name: "Remove" }));
  await screen.findByText("No watched directories");
  await waitFor(() => expect(client.isMutating()).toBe(0));
  await reconnect(client);
  expect(backend.calls.map(({ command }) => command)).toEqual([
    "listWatchedDirectories",
    "pickAndWatchDirectory",
    "removeWatchedDirectory",
    "listWatchedDirectories",
  ]);
});
