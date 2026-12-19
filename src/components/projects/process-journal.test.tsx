import { beforeEach, afterEach, expect, test } from "bun:test";
import { act, fireEvent, screen } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { buildFixture, projectFixture } from "@/test/project";
import { renderWithProviders } from "@/test/render";
import { mockPlatform } from "@/test/platform";
import { withRouter } from "@/test/router";
import { projectProcesses } from "@/lib/project-workspace";
import type { ComponentProps } from "react";
import { JournalTabs, ProjectProcesses, useProcessJournal } from "./process-journal";

let restorePlatform: () => void;
beforeEach(() => {
  restorePlatform = mockPlatform("linux");
});
afterEach(() => {
  restorePlatform();
  clearMocks();
});

function Panel(props: Omit<ComponentProps<typeof ProjectProcesses>, "journal">) {
  const journal = useProcessJournal(props);
  return <ProjectProcesses {...props} journal={journal} />;
}

test("keyboard focus reveals the entire name of a clipped process tab", async () => {
  mockCommands();
  const label = "International customer queue processing jobs in Japanese";
  await renderWithProviders(
    <JournalTabs
      panes={[{ name: "jobs", label, state: "running" }]}
      selected="jobs"
      onSelect={() => {}}
    >
      Output
    </JournalTabs>,
  );
  const tab = screen.getByRole("tab");
  const calls: unknown[] = [];
  tab.scrollIntoView = (options) => {
    calls.push(options);
  };
  await act(async () => {
    tab.focus();
  });
  expect(screen.getAllByText(label)).toHaveLength(1);
  tab.blur();
  const text = screen.getByText(label);
  Object.defineProperties(text, { clientWidth: { value: 192 }, scrollWidth: { value: 353 } });
  await act(async () => {
    tab.focus();
  });
  expect(calls).toContainEqual({ block: "nearest", inline: "nearest" });
  await screen.findByText(label, { selector: '[data-slot="tooltip-content"]' });
  expect(document.activeElement === tab).toBe(true);
});

test("a queue stays available while a server is compiling and the tabs keep separate logs", async () => {
  const project = { ...projectFixture(), server: "laravel-rust" as const };
  const { rows, details } = projectProcesses(
    project,
    [
      {
        name: "dev:server",
        status: { state: "starting" },
        output: ["Compiling shop"],
        build: buildFixture({ activity: "shop", progress: { done: 2, total: 5 } }),
      },
      { name: "dev:queue", status: { state: "running" }, output: ["Ready for jobs"] },
      { name: "dev:vite", status: { state: "paused" }, output: [] },
    ],
    [],
  );
  const calls: unknown[] = [];
  mockCommands();
  await renderWithProviders(
    withRouter(
      <Panel
        project={project}
        rows={rows}
        details={details}
        busy={false}
        phpState="unknown"
        add
        error={null}
        change={(start, name) => calls.push([start, name])}
      />,
    ),
  );
  expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("2");
  expect(screen.getByText("Compiling shop")).toBeTruthy();
  fireEvent.click(screen.getByRole("tab", { name: /Queue worker/ }));
  expect(screen.queryByText("Compiling shop")).toBeNull();
  expect(screen.getByText("Ready for jobs")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Stop Queue worker" }));
  expect(calls).toEqual([[false, "dev:queue"]]);
  fireEvent.click(screen.getByRole("tab", { name: /Vite/ }));
  expect(screen.getByText("Vite resumes when sharing stops.")).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Start Vite" })).toBeNull();
});

test("selection freezes a rolling buffer until the reader returns to the latest logs", async () => {
  const project = { ...projectFixture(), server: "laravel-rust" as const };
  mockCommands();
  const panel = (output: string[]) => {
    const { rows, details } = projectProcesses(
      project,
      [
        { name: "dev:server", status: { state: "running" }, output },
        { name: "dev:queue", status: { state: "running" }, output: ["queue"] },
      ],
      [],
    );
    return withRouter(
      <Panel
        project={project}
        rows={rows}
        details={details}
        busy={false}
        phpState="unknown"
        add
        error={null}
        change={() => {}}
      />,
    );
  };
  const { rerender } = await renderWithProviders(
    panel(["before", "request 11", "repeat", "repeat"]),
  );
  const line = screen.getByText("request 11");
  const selection = window.getSelection()!;
  const range = document.createRange();
  range.selectNodeContents(line);
  act(() => {
    selection.removeAllRanges();
    selection.addRange(range);
    fireEvent(document, new Event("selectionchange"));
  });
  rerender(panel(["request 11", "repeat", "repeat", "request 16"]));
  expect(line.isConnected).toBe(true);
  expect(line.textContent).toBe("request 11");
  expect(screen.queryByText("request 16")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Show latest logs" }));
  expect(screen.getByText("request 16")).toBeTruthy();
  expect(screen.queryByText("before")).toBeNull();
  expect(document.activeElement === screen.getByRole("region")).toBe(true);
});

test("a process refresh failure leaves the diagnostic and the last logs readable", async () => {
  const project = { ...projectFixture(), server: "laravel-rust" as const };
  const message = "Cannot connect to local daemon: " + "connection timed out. ".repeat(20);
  const { rows, details } = projectProcesses(
    project,
    [{ name: "dev:server", status: { state: "running" }, output: ["Last known output"] }],
    [],
  );
  mockCommands();
  await renderWithProviders(
    withRouter(
      <Panel
        project={project}
        rows={rows}
        details={details}
        busy={false}
        phpState="unknown"
        add
        error={new Error(message)}
        change={() => {}}
      />,
    ),
  );
  expect(screen.getByRole("alert").textContent?.trim()).toBe(message.trim());
  expect(screen.getByRole("region", { name: "Logs" }).textContent).toContain("Last known output");
});

test("a pending process action keeps focus without accepting a second activation", async () => {
  const project = { ...projectFixture(), server: "laravel-rust" as const };
  const { rows, details } = projectProcesses(
    project,
    [
      { name: "dev:server", status: { state: "running" }, output: [] },
      { name: "dev:queue", status: { state: "running" }, output: [] },
    ],
    [],
  );
  mockCommands();
  const calls: (string | undefined)[] = [];
  const render = (busy: boolean, error?: Error) =>
    withRouter(
      <Panel
        project={project}
        rows={rows}
        details={details}
        busy={busy}
        phpState="unknown"
        add
        error={error}
        change={(_, name) => calls.push(name)}
      />,
    );
  const { rerender } = await renderWithProviders(render(false));
  const stop = screen.getByRole("button", { name: "Stop server" });
  stop.focus();
  fireEvent.click(stop);
  rerender(render(true));
  expect(stop.getAttribute("aria-disabled")).toBe("true");
  expect(stop.hasAttribute("disabled")).toBe(false);
  fireEvent.click(stop);
  expect(calls).toEqual(["dev:server"]);
  rerender(render(false, new Error("Stop failed")));
  expect(screen.getByRole("alert").textContent).toBe("Stop failed");
  expect(document.activeElement === stop).toBe(true);
});
