import { beforeEach, afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import type { AppError } from "@/bindings";
import type { ManualProcess, ProcessView, Project } from "@/types";
import { buildFixture, projectFixture } from "@/test/project";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { mockPlatform } from "@/test/platform";
import { withRouter } from "@/test/router";
import { team } from "@/test/team";
import i18n from "@/i18n";
import { projectKeys, teamKeys, tunnelKeys, phpKeys } from "@/lib/query-keys";
import { ProjectWorkspace } from "./projects/project-workspace";

let restorePlatform: () => void;
beforeEach(() => {
  restorePlatform = mockPlatform("linux");
});
afterEach(async () => {
  restorePlatform();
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
    if (cmd === "restart_native_octane_server") {
      calls.push([cmd, args]);
      return { state: "running", port: 17011 };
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
  fireEvent.click(screen.getByRole("button", { name: "Stop all" }));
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
      output: ["Compiling atelier"],
      build: buildFixture({ activity: "atelier", progress: { done: 2, total: 5 } }),
    },
  ]);
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("2");
  expect(screen.getByRole("button", { name: "Share" }).hasAttribute("disabled")).toBe(true);
  client.setQueryData<ProcessView[]>(projectKeys.processes("shop"), [
    {
      name: "dev:server",
      status: { state: "starting" },
      build: buildFixture({
        errors: 1,
        problem: { message: "mismatched types", location: "src/main.rs:3:8" },
        watching: true,
      }),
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

test.each(["macos", "windows"] as const)(
  "project buttons keep their dialog hints on %s",
  async (os) => {
    restorePlatform();
    restorePlatform = mockPlatform(os);
    await mount([]);
    for (const name of ["Manage processes", "Rust"]) {
      expect(screen.getByRole("button", { name }).getAttribute("aria-haspopup")).toBe("dialog");
    }
  },
);

test("saving the first process closes the form and reopening the manager lists it", async () => {
  await mount([]);
  const manage = () => screen.getByRole("button", { name: "Manage processes" });
  expect(manage().hasAttribute("aria-haspopup")).toBe(false);
  expect(screen.getByRole("button", { name: "Rust" }).hasAttribute("aria-haspopup")).toBe(false);
  expect(manage().getAttribute("aria-expanded")).toBe("false");
  const trigger = manage();
  await act(async () => {
    fireEvent.click(trigger);
  });
  const dialog = await screen.findByRole("dialog");
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  expect(trigger.getAttribute("aria-controls")).toBe(dialog.id);
  fireEvent.change(await screen.findByLabelText("Process name"), { target: { value: "web" } });
  fireEvent.change(screen.getByLabelText("Command"), { target: { value: "npm run dev" } });
  fireEvent.click(screen.getByLabelText("Serve on the project domain"));
  fireEvent.change(screen.getByLabelText("Port · 1-65535"), { target: { value: "3123" } });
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

test("a staggered refresh of the domain and process list keeps the editor and trigger mounted", async () => {
  const { client, show } = await mount([]);
  const custom: Project = { ...project, server: "custom", manual_port: null };
  await show(custom);
  const trigger = screen.getByRole("button", { name: "Manage processes" });
  trigger.focus();
  await act(async () => {
    fireEvent.click(trigger);
  });
  const name = await screen.findByLabelText<HTMLInputElement>("Process name");
  fireEvent.change(name, { target: { value: "web" } });
  // The domain can arrive before the first matching process.
  await show({ ...custom, manual_port: 3123 });
  await waitFor(() => expect(screen.queryByRole("tab", { hidden: true }) === null).toBe(true));
  expect(name.isConnected).toBe(true);
  expect(name.value).toBe("web");
  await act(async () => {
    client.setQueryData<ManualProcess[]>(projectKeys.manual(project.id), [
      { name: "web", command: "npm run dev", port: 3123, serves_domain: true },
    ]);
  });
  await screen.findByRole("tab", { hidden: true });
  expect(name.isConnected).toBe(true);
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  });
  await waitFor(() => expect(document.activeElement === trigger).toBe(true));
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
  const port = screen.getByLabelText<HTMLInputElement>("Port · 1-65535");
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
  // Disabling a pending submit clears keyboard focus in the WebView.
  (document.activeElement as HTMLElement)?.blur();
  pending.reject(new Error("Port in use"));
  const alert = await screen.findByText(/Port in use/);
  expect(alert.getAttribute("role")).toBe("alert");
  await waitFor(() => expect(document.activeElement === alert).toBe(true));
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

test("the project controls name the whole group while the journal targets only the failed server", async () => {
  const { calls } = await mount([
    {
      name: "dev:server",
      status: { state: "exited", reason: "exit 1" },
      build: buildFixture({ errors: 1, problem: { message: "failed", location: null } }),
      output: ["error: failed"],
    },
    { name: "dev:queue", status: { state: "running" }, output: ["Ready"] },
  ]);
  expect(screen.getByRole("button", { name: "Stop all" }).textContent).toBe("Stop all");
  expect(screen.getByRole("button", { name: "Start all" }).textContent).toBe("Start all");
  expect(screen.getByText("Running processes will stay active.")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Start server" }));
  await screen.findByRole("button", { name: "Stop server" });
  expect(calls).toEqual([["start_project_processes", { id: "shop", name: "dev:server" }]]);
});

test("production preserves the selected process and the server progress summary", async () => {
  const { show, client } = await mount([
    {
      name: "dev:server",
      status: { state: "starting" },
      output: [],
      build: buildFixture({ activity: "app", progress: { done: 7, total: 40 } }),
    },
    { name: "dev:queue", status: { state: "running" }, output: ["Job complete"] },
  ]);
  fireEvent.click(screen.getByRole("tab", { name: /Queue worker/ }));
  expect(screen.getByText("7 of 40 steps")).toBeTruthy();
  expect(screen.getByRole("timer")).toBeTruthy();
  show(project, "production");
  await screen.findByText("No server linked", { selector: "h2" });
  show(project, "development");
  await screen.findByRole("tab", { name: /Queue worker/, selected: true });
  expect(screen.getByText("Job complete")).toBeTruthy();
  expect(screen.getByText("7 of 40 steps")).toBeTruthy();
  client.setQueryData<ProcessView[]>(projectKeys.processes(project.id), [
    { name: "dev:server", status: { state: "running" }, output: ["ready"] },
    { name: "dev:queue", status: { state: "running" }, output: ["Job complete"] },
  ]);
  await waitFor(() => expect(screen.queryByRole("timer") === null).toBe(true));
  expect(screen.queryByText("7 of 40 steps") === null).toBe(true);
});

test("an Octane exit exposes its output and retries only this project's server", async () => {
  const { show, calls, client } = await mount([]);
  client.setQueryData(projectKeys.nativeOctane(project.id), {
    state: "exited",
    status: "exit 1",
    output: ["Cannot bind to port 17011"],
  });
  show({ ...project, server: "php", octane: true }, "development");
  await screen.findByText("Cannot bind to port 17011");
  expect(screen.queryByText("Add a process to follow its output here.") === null).toBe(true);
  expect(screen.getByRole("button", { name: "Copy logs" })).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Restart Octane" }));
  await screen.findByText("Running on port 17011");
  expect(calls).toEqual([["restart_native_octane_server", { id: project.id }]]);
  expect(screen.queryByText("Cannot bind to port 17011") === null).toBe(true);
  expect(screen.queryByRole("alert") === null).toBe(true);
});

test("returning through production keeps a frozen reading offset until resuming live output", async () => {
  const page = (output: string[]): ProcessView[] => [
    { name: "dev:server", status: { state: "running" }, output },
    { name: "dev:queue", status: { state: "running" }, output: ["Job complete"] },
  ];
  const { show, client } = await mount(page(["first request", "second request"]));
  const logs = screen.getByRole("region", { name: "Logs" });
  Object.defineProperties(logs, { scrollHeight: { value: 600 }, clientHeight: { value: 200 } });
  logs.scrollTop = 70;
  fireEvent.scroll(logs);
  fireEvent.click(screen.getByRole("tab", { name: /Queue worker/ }));
  show(project, "production");
  await screen.findByText("No server linked", { selector: "h2" });
  client.setQueryData<ProcessView[]>(
    projectKeys.processes(project.id),
    page(["second request", "new request"]),
  );
  show(project, "development");
  fireEvent.click(await screen.findByRole("tab", { name: /Server/ }));
  await screen.findByText("first request");
  expect(screen.queryByText("new request") === null).toBe(true);
  fireEvent.click(await screen.findByRole("button", { name: "Show latest logs" }));
  await screen.findByText("new request");
  expect(screen.queryByText("first request") === null).toBe(true);
});
