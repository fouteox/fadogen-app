import { afterEach, beforeEach, expect, test } from "bun:test";
import { onlineManager, type QueryClient } from "@tanstack/react-query";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { ToolchainPage } from "@/components/toolchain-page";
import { WatchedDirectoriesDialog } from "@/components/watched-directories-dialog";
import type { NativeOctaneState, TunnelState, WatchedDirectory } from "@/bindings";
import type { Project } from "@/types";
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
  const calls: string[] = [];
  let name = "first";
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === "list_projects") return [{ ...project, name } satisfies Project];
    if (cmd === "get_project") return project;
    if (cmd === "get_native_octane_state") return { state: "off" } satisfies NativeOctaneState;
    if (cmd === "project_activity") return {};
    if (cmd === "stop_project_processes") return null;
    return [];
  });
  const { client } = await renderWithProviders(<LocalProjects />);
  fireEvent.click(await screen.findByRole("button", { name: "Stop" }));
  await screen.findByText("Stopped");
  const afterStop = calls.slice(calls.indexOf("stop_project_processes") + 1);
  expect(afterStop).toContain("project_processes");
  expect(afterStop).toContain("project_activity");
  name = "refreshed";
  fireEvent.click(screen.getByText("Refresh"));
  await screen.findByText("refreshed");
  await reconnect(client);
  expect(calls.filter((cmd) => cmd === "stop_project_processes")).toHaveLength(1);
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
  const calls: string[] = [];
  mockIPC((cmd) => {
    if (cmd === "get_all_tunnel_statuses") {
      return {
        [project.id]: {
          status: "running",
          url: "https://preview.example.org",
        } satisfies TunnelState,
      };
    }
    if (cmd === "local_vite_assets") return false;
    calls.push(cmd);
    if (cmd === "start_quick_tunnel") throw new Error("offline");
    return null;
  });
  const { client } = await renderWithProviders(<Sharing />);
  fireEvent.click(await screen.findByText("Close"));
  fireEvent.click(await screen.findByText("Open"));
  await screen.findByText("Failed");
  await reconnect(client);
  expect(calls).toEqual(["stop_quick_tunnel", "start_quick_tunnel"]);
});

for (const language of ["rust", "go"] as const) {
  test(`${language} checks the compiler offline and reports download failure without replay`, async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      if (cmd === "list_projects")
        return [{ ...project, server: `laravel-${language}` } satisfies Project];
      calls.push(cmd);
      if (cmd === "get_compiler") return null;
      throw new Error("download failed");
    });
    const { client } = await renderWithProviders(withRouter(<ToolchainPage language={language} />));
    await screen.findByText("No compiler detected");
    fireEvent.click(await screen.findByRole("button", { name: /^Prepare / }));
    await screen.findByRole("alert");
    await waitFor(() => expect(client.isFetching()).toBe(0));
    await reconnect(client);
    expect(calls).toEqual(["get_compiler", `prepare_project_${language}`, "get_compiler"]);
  });
}

test("the project list can add and remove a watched directory offline without replay", async () => {
  const calls: string[] = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === "list_watched_directories") return [];
    if (cmd === "pick_and_watch_directory") {
      return {
        id: "work",
        path: "/work",
        created_at: project.created_at,
      } satisfies WatchedDirectory;
    }
    return null;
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
  expect(calls).toEqual([
    "list_watched_directories",
    "pick_and_watch_directory",
    "remove_watched_directory",
    "list_watched_directories",
  ]);
});
