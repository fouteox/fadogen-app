import { afterEach, expect, spyOn, test } from "bun:test";
import { useState } from "react";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { useProject } from "@/hooks/queries/use-projects";
import { projectFixture } from "@/test/project";
import { projectKeys, tunnelKeys } from "@/lib/query-keys";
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
    const client = testQueryClient();
    client.setQueryData(projectKeys.detail(project.id), project);
    await renderWithProviders(<Address project={project} />, { client });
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
  client.setQueryData(projectKeys.detail(project.id), project);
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
  client.setQueryData(projectKeys.detail(project.id), project);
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

function CurrentAddress({ id }: { id: string }) {
  const { data } = useProject(id);
  return data ? <Address project={data} /> : null;
}

const button = (name: string) => screen.getByRole("button", { name });

test("password changes stay locked through remount and project refresh, only for this project", async () => {
  const local: Project = { ...projectFixture(), sharing_password: "old" };
  const other: Project = { ...local, id: "other" };
  const rotation = Promise.withResolvers<null>();
  const refresh = Promise.withResolvers<Project>();
  let rotations = 0;
  let reads = 0;
  mockIPC((cmd) => {
    if (cmd === "set_sharing_password") {
      rotations++;
      return rotation.promise;
    }
    if (cmd === "get_project") {
      reads++;
      return refresh.promise;
    }
    return null;
  });
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(local.id), local);
  client.setQueryData(projectKeys.detail(other.id), other);
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [local.id]: { status: "running", url: "https://local.example" },
    [other.id]: { status: "running", url: "https://other.example" },
  });
  const { rerender } = await renderWithProviders(<CurrentAddress id={local.id} />, { client });
  fireEvent.click(button("Show password"));
  const renew = button("Regenerate");
  fireEvent.click(renew);
  fireEvent.click(renew);
  await waitFor(() => expect(rotations).toBe(1));
  rerender(<Address key={other.id} project={other} />);
  expect(button("Regenerate").hasAttribute("disabled")).toBe(false);
  rerender(<CurrentAddress id={local.id} />);
  for (const name of ["Show password", "Copy password", "Copy invitation", "Regenerate"]) {
    expect(button(name).hasAttribute("disabled")).toBe(true);
  }
  expect(button("Stop sharing").hasAttribute("disabled")).toBe(false);
  fireEvent.click(button("Regenerate"));
  rotation.resolve(null);
  await waitFor(() => expect(reads).toBe(1));
  expect(rotations).toBe(1);
  expect(button("Copy invitation").hasAttribute("disabled")).toBe(true);
  const updated = { ...local, sharing_password: "renewed" };
  refresh.resolve(updated);
  await waitFor(() => expect(button("Copy invitation").hasAttribute("disabled")).toBe(false));
  expect(screen.queryByText("renewed")).toBeNull();
  fireEvent.click(button("Copy invitation"));
  await waitFor(async () =>
    expect(await navigator.clipboard.readText()).toContain("Password: renewed"),
  );
});

test("a replacement secret starts hidden and clears completed and late copy feedback", async () => {
  const project: Project = { ...projectFixture(), sharing_password: "old" };
  mockIPC(() => null);
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(project.id), project);
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [project.id]: { status: "running", url: "https://local.example" },
  });
  const { rerender } = await renderWithProviders(<Address project={project} />, { client });
  fireEvent.click(button("Show password"));
  fireEvent.click(button("Copy invitation"));
  await screen.findByRole("button", { name: "Copied!" });
  const write = Promise.withResolvers<void>();
  const clipboard = spyOn(navigator.clipboard, "writeText").mockReturnValueOnce(write.promise);
  try {
    fireEvent.click(button("Copy password"));
    expect(clipboard).toHaveBeenCalledWith("old");
    rerender(<Address project={{ ...project, sharing_password: "new" }} />);
    await act(async () => write.resolve());
    expect(screen.queryByText("new")).toBeNull();
    expect(screen.queryByRole("button", { name: "Copied!" })).toBeNull();
    expect(button("Show password")).toBeTruthy();
    expect(button("Copy invitation")).toBeTruthy();
  } finally {
    clipboard.mockRestore();
  }
});

test.each(["failed", "running", "idle"] as const)(
  "a rejected share after %s keeps its explanation and allows retry",
  async (status) => {
    const project = projectFixture();
    const proxy = Promise.withResolvers<string>();
    const client = testQueryClient();
    client.setQueryData(projectKeys.detail(project.id), project);
    client.setQueryData(tunnelKeys.statuses(), {});
    client.setQueryData(tunnelKeys.assets(project.id), false);
    let attempts = 0;
    mockIPC((cmd) => {
      if (cmd === "start_quick_tunnel")
        return ++attempts === 1 ? proxy.promise : "https://retry.example";
      return null;
    });
    const { rerender } = await renderWithProviders(<Address project={project} />, { client });
    async function share() {
      fireEvent.click(button("Share"));
      const popup = within(await screen.findByRole("dialog"));
      fireEvent.click(popup.getByRole("button", { name: "Share" }));
    }
    await share();
    await screen.findByText("Starting tunnel…");
    const event: TunnelState =
      status === "running"
        ? { status, url: "https://early.example" }
        : status === "failed"
          ? { status, error: "Tunnel exited" }
          : { status };
    await act(async () => {
      client.setQueryData(tunnelKeys.statuses(), { [project.id]: event });
    });
    rerender(<Address key="return" project={project} />);
    expect(screen.queryByText("Copy invitation")).toBeNull();
    expect(screen.queryByTitle("https://early.example")).toBeNull();
    proxy.reject(new Error("Proxy refused"));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe(status === "failed" ? "Tunnel exited" : "Proxy refused");
    await share();
    await screen.findByTitle("https://retry.example");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(attempts).toBe(2);
  },
);

test("late proxy confirmation cannot reopen a tunnel that already closed", async () => {
  const project = projectFixture();
  const proxy = Promise.withResolvers<string>();
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(project.id), project);
  client.setQueryData(tunnelKeys.statuses(), {});
  client.setQueryData(tunnelKeys.assets(project.id), false);
  mockIPC((cmd) => (cmd === "start_quick_tunnel" ? proxy.promise : null));
  await renderWithProviders(<Address project={project} />, { client });
  fireEvent.click(button("Share"));
  const popup = within(await screen.findByRole("dialog"));
  fireEvent.click(popup.getByRole("button", { name: "Share" }));
  await screen.findByText("Starting tunnel…");
  await act(async () => {
    client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
      [project.id]: { status: "idle" },
    });
  });
  proxy.resolve("https://closed.example");
  await screen.findByRole("button", { name: "Share" });
  expect(screen.queryByTitle("https://closed.example")).toBeNull();
});

test("failed refresh withholds old credentials and retry only rereads the project", async () => {
  const local: Project = { ...projectFixture(), sharing_password: "old" };
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(local.id), local);
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [local.id]: { status: "running", url: "https://local.example" },
  });
  const calls: string[] = [];
  let failed = false;
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === "get_project") {
      if (!failed) {
        failed = true;
        throw new Error("offline");
      }
      return { ...local, sharing_password: "renewed" };
    }
    return null;
  });
  await renderWithProviders(<CurrentAddress id={local.id} />, { client });
  fireEvent.click(button("Regenerate"));
  await screen.findByText("Could not verify the sharing password.");
  expect(screen.queryByRole("button", { name: "Show password" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Copy password" })).toBeNull();
  expect(button("Copy invitation").hasAttribute("disabled")).toBe(true);
  expect(button("Stop sharing").hasAttribute("disabled")).toBe(false);
  fireEvent.click(button("Retry"));
  await waitFor(() => expect(button("Copy invitation").hasAttribute("disabled")).toBe(false));
  fireEvent.click(button("Copy invitation"));
  await waitFor(async () =>
    expect(await navigator.clipboard.readText()).toContain("Password: renewed"),
  );
  expect(calls).toEqual(["set_sharing_password", "get_project", "get_project"]);
});
