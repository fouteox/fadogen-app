import { afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import type { AppError, ProcessView, Project, ManualProcess } from "@/bindings";
import { projectFixture } from "@/test/project";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { withRouter } from "@/test/router";
import { team } from "@/test/team";
import i18n from "@/i18n";
import { projectKeys, teamKeys, tunnelKeys, phpKeys } from "@/lib/query-keys";
import { ProjectWorkspace } from "./projects/project-workspace";

afterEach(async () => {
  clearMocks();
  localStorage.clear();
  await i18n.changeLanguage("en");
});
const project: Project = { ...projectFixture(), id: "shop", server: "laravel-rust" };
async function mount(
  views: ProcessView[],
  language = "en",
  failure?: AppError,
  save?: () => Promise<null>,
) {
  const calls: unknown[] = [];
  let stored: ManualProcess[] = [];
  const client = testQueryClient();
  client.setQueryData(teamKeys.currentTeam(), team);
  client.setQueryData(projectKeys.processes(project.id), views);
  client.setQueryData(projectKeys.manual(project.id), []);
  client.setQueryData(projectKeys.nativeOctane(project.id), { state: "off" });
  client.setQueryData(phpKeys.versions(), []);
  client.setQueryData(tunnelKeys.statuses(), {});
  mockIPC((cmd, args) => {
    if (cmd === "project_processes") return views;
    if (cmd === "manual_processes") return stored;
    if (cmd === "save_project_process") {
      if (save) return save();
      stored = [(args as { process: ManualProcess }).process];
      return null;
    }
    if (cmd === "detect_installed_ides") return [];
    if (cmd === "start_project_processes" || cmd === "stop_project_processes") {
      calls.push([cmd, args]);
      if (failure) throw failure;
      const name = (args as { name: string | null }).name;
      const start = cmd === "start_project_processes";
      if (name)
        views = views.map((v) =>
          v.name === name ? { ...v, status: { state: start ? "running" : "stopped" } } : v,
        );
      else
        views = start
          ? [
              {
                name: "dev:server",
                status: { state: "running" },
                output: ["listening on loopback"],
              },
              {
                name: "dev:queue",
                status: { state: "exited", reason: "exit 7" },
                output: ["queue crashed"],
              },
            ]
          : [];
    }
    return null;
  });
  const render = (p: Project, space?: "development" | "production") =>
    withRouter(<ProjectWorkspace key={p.id} project={p} space={space} onChange={() => {}} />);
  const { rerender } = await renderWithProviders(render(project), { client, language });
  return {
    calls,
    client,
    show: (p: Project, space?: "development" | "production") => rerender(render(p, space)),
  };
}

test("a single start runs the stack and keeps process logs separate", async () => {
  const { calls } = await mount([]);
  expect(screen.queryByRole("button", { name: "Start server" })).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Start" }));
  await screen.findByText("listening on loopback");
  fireEvent.click(screen.getByRole("tab", { name: /Queue worker/ }));
  expect(await screen.findByText("queue crashed")).toBeTruthy();
  expect(screen.queryByText("listening on loopback")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Stop" }));
  await waitFor(() =>
    expect(screen.queryByRole("tab", { name: /Queue worker/ }) === null).toBe(true),
  );
  expect(calls).toEqual([
    ["start_project_processes", { id: "shop", name: null }],
    ["stop_project_processes", { id: "shop", name: null }],
  ]);
});

test("stopping one process leaves a start button targeting only that process", async () => {
  const { calls } = await mount(
    ["dev:server", "dev:queue"].map((name) => ({ name, status: { state: "running" }, output: [] })),
  );
  fireEvent.click(screen.getByRole("tab", { name: /Queue worker/ }));
  fireEvent.click(screen.getByRole("button", { name: "Stop Queue worker" }));
  await screen.findByRole("button", { name: "Start all" });
  fireEvent.click(await screen.findByRole("button", { name: "Start Queue worker" }));
  await screen.findByRole("button", { name: "Stop Queue worker" });
  expect(calls).toEqual([
    ["stop_project_processes", { id: "shop", name: "dev:queue" }],
    ["start_project_processes", { id: "shop", name: "dev:queue" }],
  ]);
});

test("a polled compiler error replaces progress without offering a second start", async () => {
  const { client } = await mount([
    {
      name: "dev:server",
      status: { state: "starting" },
      output: ["Compiling atelier", "Building [==>  ] 2/5: atelier"],
    },
  ]);
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("2");
  expect(screen.getByRole("button", { name: "Share" }).hasAttribute("disabled")).toBe(true);
  client.setQueryData<ProcessView[]>(projectKeys.processes("shop"), [
    {
      name: "dev:server",
      status: { state: "starting" },
      output: [
        "error[E0308]: mismatched types",
        " --> src/main.rs:3:8",
        "[nodemon] app crashed - waiting for file changes before starting...",
      ],
    },
  ]);
  expect(await screen.findByText("src/main.rs:3:8")).toBeTruthy();
  expect(screen.getByText("Save the file to rebuild.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Start" })).toBeNull();
  expect(screen.queryByRole("progressbar")).toBeNull();
});

test("an outdated Rust points to the language page and never exposes the PHP mode", async () => {
  await i18n.changeLanguage("fr");
  await mount([], "fr", { kind: "rustOutdated", message: "outdated", args: { minimum: "1.99" } });
  fireEvent.click(screen.getByRole("button", { name: "Démarrer" }));
  expect((await screen.findByRole("alert")).textContent).toBe(
    "Ce projet nécessite Rust 1.99 ou une version ultérieure. Ouvrez Rust dans la barre latérale pour le mettre à jour.",
  );
  fireEvent.click(screen.getByRole("button", { name: "Rust" }));
  await screen.findByRole("dialog");
  expect(screen.queryByRole("combobox", { name: "Mode local" })).toBeNull();
  expect(screen.queryByText(/PHP-FPM/)).toBeNull();
});

test("the last space is remembered per project and deep links take priority", async () => {
  localStorage.setItem("project-space:shop", "production");
  const { show } = await mount([]);
  await screen.findByText("No server linked", { selector: "h2" });
  show({ ...project, id: "other" });
  await screen.findByRole("button", { name: "Start" });
  expect(localStorage.getItem("project-space:shop")).toBe("production");
  show(project, "development");
  await waitFor(() => expect(localStorage.getItem("project-space:shop")).toBe("development"));
});

test("saving the first process closes the form and reopening the manager lists it", async () => {
  await mount([]);
  const manage = () => screen.getByRole("button", { name: "Manage processes" });
  await act(async () => {
    fireEvent.click(manage());
  });
  fireEvent.change(await screen.findByLabelText("Process name"), { target: { value: "web" } });
  fireEvent.change(screen.getByLabelText("Command"), { target: { value: "npm run dev" } });
  fireEvent.click(screen.getByLabelText("Serve on the project domain"));
  fireEvent.change(screen.getByLabelText("Port"), { target: { value: "3123" } });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
  });
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
  await screen.findByRole("tab", { name: /web/ });
  await act(async () => {
    fireEvent.click(manage());
  });
  await screen.findByRole("button", { name: "Edit web" });
  screen.getByRole("button", { name: "Remove web" });
});

test("Escape cannot hide a rejected save and the draft stays editable", async () => {
  const pending = Promise.withResolvers<null>();
  await mount([], "en", undefined, () => pending.promise);
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Manage processes" }));
  });
  const name = await screen.findByLabelText<HTMLInputElement>("Process name");
  fireEvent.change(name, { target: { value: "Web 日本語" } });
  const command = screen.getByLabelText<HTMLInputElement>("Command");
  fireEvent.change(command, { target: { value: "npm run dev" } });
  const port = screen.getByLabelText<HTMLInputElement>("Port");
  fireEvent.change(port, { target: { value: "03000" } });
  const escape = () =>
    fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape", code: "Escape" });
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    escape();
  });
  const saving = await screen.findByRole("button", { name: "Saving..." });
  expect(saving.hasAttribute("disabled")).toBe(true);
  await waitFor(() => expect(screen.queryByRole("button", { name: "Close" }) === null).toBe(true));
  escape();
  pending.reject(new Error("Port in use"));
  expect((await screen.findByRole("alert")).textContent).toContain("Port in use");
  expect(name.value).toBe("Web 日本語");
  expect(command.value).toBe("npm run dev");
  expect(port.value).toBe("03000");
  fireEvent.change(port, { target: { value: "3001" } });
  expect(port.value).toBe("3001");
  await screen.findByRole("button", { name: "Close" });
  await act(async () => {
    escape();
  });
  await waitFor(() => expect(screen.queryByRole("dialog") === null).toBe(true));
});
