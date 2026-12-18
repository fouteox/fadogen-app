import { afterEach, expect, test } from "bun:test";
import { useState } from "react";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { projectFixture } from "@/test/project";
import { tunnelKeys } from "@/lib/query-keys";
import type { Project, TunnelState } from "@/bindings";
import { ProjectAddress } from "./project-address";

afterEach(() => clearMocks());

function Address({ project }: { project: Project }) {
  const [setup, onSetup] = useState(false);
  return <ProjectAddress project={project} ready open={() => {}} setup={setup} onSetup={onSetup} />;
}

test.each([true, false])(
  "sharing takes an explicit click with local Vite assets %p",
  async (build) => {
    const calls: unknown[] = [];
    const project = projectFixture();
    mockIPC((cmd, args) => {
      if (cmd === "get_all_tunnel_statuses") return {};
      if (cmd === "local_vite_assets") return build;
      calls.push([cmd, args]);
      return "https://public.example";
    });
    await renderWithProviders(<Address project={project} />);
    fireEvent.click(screen.getByRole("button", { name: "Share" }));
    const popover = within(await screen.findByRole("dialog"));
    if (build) expect(await popover.findByText(/Visitors cannot reach/)).toBeTruthy();
    const share = await popover.findByRole("button", {
      name: build ? "Build assets and share" : "Share",
    });
    await waitFor(() => expect(share.hasAttribute("disabled")).toBe(false));
    expect(calls).toHaveLength(0);
    fireEvent.click(share);
    await waitFor(() =>
      expect(calls).toEqual([["start_quick_tunnel", { projectId: project.id, build }]]),
    );
  },
);

test("a live invitation hides the password by default and can be stopped in one click", async () => {
  const project: Project = { ...projectFixture(), sharing_password: "temporary-pass" };
  const client = testQueryClient();
  const calls: unknown[] = [];
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [project.id]: { status: "running", url: "https://public.example" },
  });
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    return null;
  });
  await renderWithProviders(<Address project={project} />, { client });
  expect(screen.queryByText("temporary-pass")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show password" }));
  expect(screen.getByText("temporary-pass")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Stop sharing" }));
  await waitFor(() => expect(calls).toEqual([["stop_quick_tunnel", { projectId: project.id }]]));
});

test("a container cannot open a tunnel", async () => {
  mockIPC(() => ({}));
  await renderWithProviders(<Address project={projectFixture("container")} />);
  expect(screen.getByText("Sharing requires native mode.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Share" })).toBeNull();
});
test("an active tunnel can be stopped after the local server stops", async () => {
  const project = projectFixture();
  const client = testQueryClient();
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [project.id]: { status: "running", url: "https://preview.example" },
  });
  const calls: string[] = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    return null;
  });
  await renderWithProviders(
    <ProjectAddress
      project={project}
      ready={false}
      setup={false}
      open={() => {}}
      onSetup={() => {}}
    />,
    { client },
  );
  fireEvent.click(screen.getByRole("button", { name: "Stop sharing" }));
  await waitFor(() => expect(calls).toEqual(["stop_quick_tunnel"]));
});
