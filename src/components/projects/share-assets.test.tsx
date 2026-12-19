import { afterEach, expect, spyOn, test } from "bun:test";
import { useState } from "react";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { useProject } from "@/hooks/queries/use-projects";
import { projectFixture } from "@/test/project";
import { projectKeys, tunnelKeys } from "@/lib/query-keys";
import type { TunnelState } from "@/bindings";
import type { Project } from "@/types";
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
  const host = "a-very-long-public-host-that-needs-truncation.trycloudflare.com";
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [project.id]: { status: "running", url: `https://${host}` },
  });
  mockIPC((cmd, args) => {
    calls.push([cmd, args]);
    return null;
  });
  await renderWithProviders(<Address project={project} />, { client });
  expect(screen.queryByText("temporary-pass")).toBeNull();
  const link = screen.getByRole("button", { name: host });
  expect(link.title).toBe(`https://${host}`);
  expect(link.tabIndex).toBe(0);
  expect(screen.getByRole("button", { name: "Copy with password" }).hasAttribute("disabled")).toBe(
    false,
  );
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
  const stopped = Promise.withResolvers<null>();
  mockIPC((cmd) => {
    calls.push(cmd);
    return stopped.promise;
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
  await screen.findByText("Stopping sharing…");
  stopped.resolve(null);
  await waitFor(() => expect(document.activeElement === button("Copy address")).toBe(true));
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
  const renew = button("Renew password");
  fireEvent.click(renew);
  const confirm = within(await screen.findByRole("dialog")).getByRole("button", {
    name: "Renew password",
  });
  fireEvent.click(confirm);
  fireEvent.click(confirm);
  await waitFor(() => expect(rotations).toBe(1));
  rerender(<Address key={other.id} project={other} />);
  expect(button("Renew password").hasAttribute("disabled")).toBe(false);
  rerender(<CurrentAddress id={local.id} />);
  for (const name of ["Show password", "Copy password", "Copy with password", "Renew password"]) {
    expect(button(name).hasAttribute("disabled")).toBe(true);
  }
  expect(button("Stop sharing").hasAttribute("disabled")).toBe(false);
  fireEvent.click(button("Renew password"));
  rotation.resolve(null);
  await waitFor(() => expect(reads).toBe(1));
  expect(rotations).toBe(1);
  expect(button("Copy with password").hasAttribute("disabled")).toBe(true);
  const updated = { ...local, sharing_password: "renewed" };
  refresh.resolve(updated);
  await waitFor(() => expect(button("Copy with password").hasAttribute("disabled")).toBe(false));
  expect(screen.queryByText("renewed")).toBeNull();
  fireEvent.click(button("Copy with password"));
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
  fireEvent.click(button("Copy with password"));
  await screen.findByText("Copied!");
  const write = Promise.withResolvers<void>();
  const clipboard = spyOn(navigator.clipboard, "writeText").mockReturnValueOnce(write.promise);
  try {
    fireEvent.click(button("Copy password"));
    expect(clipboard).toHaveBeenCalledWith("old");
    rerender(<Address project={{ ...project, sharing_password: "new" }} />);
    await act(async () => write.resolve());
    expect(screen.queryByText("new")).toBeNull();
    expect(screen.queryByText("Copied!")).toBeNull();
    expect(button("Show password")).toBeTruthy();
    expect(button("Copy with password")).toBeTruthy();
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
    expect(screen.queryByText("Copy with password")).toBeNull();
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
  fireEvent.click(button("Renew password"));
  fireEvent.click(
    within(await screen.findByRole("dialog")).getByRole("button", { name: "Renew password" }),
  );
  await screen.findByText("Could not verify the sharing password.");
  expect(screen.queryByRole("button", { name: "Show password" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Copy password" })).toBeNull();
  expect(button("Copy with password").hasAttribute("disabled")).toBe(true);
  expect(button("Stop sharing").hasAttribute("disabled")).toBe(false);
  fireEvent.click(button("Retry"));
  await waitFor(() => expect(button("Copy with password").hasAttribute("disabled")).toBe(false));
  fireEvent.click(button("Copy with password"));
  await waitFor(async () =>
    expect(await navigator.clipboard.readText()).toContain("Password: renewed"),
  );
  expect(calls).toEqual(["set_sharing_password", "get_project", "get_project"]);
});

test.each([true, false])(
  "only protected links offer a separate copy with credentials, protected %p",
  async (protectedLink) => {
    const local: Project = {
      ...projectFixture(),
      sharing_password: protectedLink ? "secret" : null,
    };
    const client = testQueryClient();
    const url = "https://preview.example";
    client.setQueryData(projectKeys.detail(local.id), local);
    client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
      [local.id]: { status: "running", url },
    });
    mockIPC(() => null);
    await renderWithProviders(<Address project={local} />, { client });
    const link = button("Copy public link");
    fireEvent.click(link);
    await screen.findByText("Copied!");
    expect(button("Copy public link") === link).toBe(true);
    expect(await navigator.clipboard.readText()).toBe(url);
    if (!protectedLink) {
      expect(screen.queryByRole("button", { name: "Copy with password" })).toBeNull();
      return;
    }
    const invite = button("Copy with password");
    fireEvent.click(invite);
    await waitFor(async () =>
      expect(await navigator.clipboard.readText()).toBe(url + "\nUsername: user\nPassword: secret"),
    );
    expect(button("Copy with password") === invite).toBe(true);
    expect(invite.textContent).toBe("Copy with password");
    expect(screen.queryByText("secret")).toBeNull();
  },
);

test.each([true, false])("a live password change needs consent, renew %p", async (renew) => {
  const local: Project = { ...projectFixture(), sharing_password: "secret" };
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(local.id), local);
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [local.id]: { status: "running", url: "https://preview.example" },
  });
  const calls: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "get_project") return { ...local, sharing_password: renew ? "new" : null };
    if (cmd === "set_sharing_password") calls.push(args);
    return null;
  });
  await renderWithProviders(<CurrentAddress id={local.id} />, { client });
  const trigger = renew
    ? button("Renew password")
    : screen.getByRole("switch", { name: "Password" });
  trigger.focus();
  fireEvent.click(trigger);
  const dialog = within(await screen.findByRole("dialog"));
  expect(dialog.getByText(renew ? /earlier invitation/ : /without a password/)).toBeTruthy();
  fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  expect(calls).toHaveLength(0);
  expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe("true");
  fireEvent.click(trigger);
  const again = within(await screen.findByRole("dialog"));
  fireEvent.click(
    again.getByRole("button", { name: renew ? "Renew password" : "Remove password" }),
  );
  await waitFor(() => expect(calls).toEqual([{ projectId: local.id, enabled: renew }]));
  await waitFor(() =>
    expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe(String(renew)),
  );
});

test("sharing keeps keyboard focus through start and stop", async () => {
  const project = projectFixture();
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(project.id), project);
  client.setQueryData(tunnelKeys.assets(project.id), false);
  client.setQueryData(tunnelKeys.statuses(), {});
  const proxy = Promise.withResolvers<string>();
  const stopped = Promise.withResolvers<null>();
  mockIPC((cmd) => {
    if (cmd === "start_quick_tunnel") return proxy.promise;
    if (cmd === "stop_quick_tunnel") return stopped.promise;
    return null;
  });
  await renderWithProviders(<Address project={project} />, { client });
  fireEvent.click(button("Share"));
  const launch = within(await screen.findByRole("dialog")).getByRole("button", { name: "Share" });
  launch.focus();
  fireEvent.click(launch);
  await screen.findByText("Starting tunnel…");
  await waitFor(() => expect(document.activeElement?.textContent?.trim()).toBe("Starting tunnel…"));
  proxy.resolve("https://link.example");
  await screen.findByRole("button", { name: "Copy public link" });
  await waitFor(() => expect(document.activeElement === button("Copy public link")).toBe(true));
  const stop = button("Stop sharing");
  stop.focus();
  fireEvent.click(stop);
  await screen.findByText("Stopping sharing…");
  expect(document.activeElement?.textContent?.trim()).toBe("Stopping sharing…");
  stopped.resolve(null);
  await screen.findByRole("button", { name: "Share" });
  await waitFor(() => expect(document.activeElement === button("Share")).toBe(true));
});

test("a rejected removal leaves the verified password and invitation intact", async () => {
  const local: Project = { ...projectFixture(), sharing_password: "kept" };
  const client = testQueryClient();
  client.setQueryData(projectKeys.detail(local.id), local);
  client.setQueryData<Record<string, TunnelState>>(tunnelKeys.statuses(), {
    [local.id]: { status: "running", url: "https://preview.example" },
  });
  const calls: string[] = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === "get_project") return local;
    if (cmd === "set_sharing_password") throw new Error("Proxy refused");
    return null;
  });
  await renderWithProviders(<CurrentAddress id={local.id} />, { client });
  fireEvent.click(screen.getByRole("switch"));
  const dialog = within(await screen.findByRole("dialog"));
  fireEvent.click(dialog.getByRole("button", { name: "Remove password" }));
  await waitFor(() => expect(calls).toEqual(["set_sharing_password", "get_project"]));
  await waitFor(() => expect(button("Copy with password").hasAttribute("disabled")).toBe(false));
  expect(screen.getByRole("switch").getAttribute("aria-checked")).toBe("true");
  fireEvent.click(button("Copy with password"));
  await waitFor(async () =>
    expect(await navigator.clipboard.readText()).toContain("Password: kept"),
  );
});
