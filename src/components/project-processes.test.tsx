import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { renderWithProviders } from "@/test/render";
import type { ProcessView } from "@/bindings";
import { ProjectProcesses } from "./project-processes";

afterEach(() => clearMocks());

test("a single start runs the stack and keeps process logs separate", async () => {
  const calls: unknown[] = [];
  let processes: ProcessView[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "project_processes") return processes;
    calls.push([cmd, args]);
    if (cmd === "start_project_processes") {
      processes = [
        { name: "dev:server", status: { state: "running" }, output: ["listening on loopback"] },
        {
          name: "dev:queue",
          status: { state: "exited", reason: "exit 7" },
          output: ["queue crashed"],
        },
      ];
    } else if (cmd === "stop_project_processes") {
      processes = [];
    }
    return null;
  });
  await renderWithProviders(<ProjectProcesses id="shop" />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Start all" }));
  expect(await screen.findByText("dev:queue")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "Logs dev:queue" }));
  expect(screen.getByText("queue crashed")).toBeTruthy();
  expect(screen.queryByText("listening on loopback")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "Stop all" }));
  await waitFor(() => expect(screen.queryByText("dev:queue") === null).toBe(true));
  expect(calls).toEqual([
    ["start_project_processes", { id: "shop", name: null }],
    ["stop_project_processes", { id: "shop", name: null }],
  ]);
});

test("stopping one process leaves a start button targeting only that process", async () => {
  const calls: unknown[] = [];
  let stopped = false;
  mockIPC((cmd, args) => {
    if (cmd === "project_processes")
      return [
        { name: "dev:server", status: { state: "running" }, output: [] },
        { name: "dev:queue", status: { state: stopped ? "stopped" : "running" }, output: [] },
      ];
    calls.push([cmd, args]);
    stopped = cmd === "stop_project_processes";
    return null;
  });
  await renderWithProviders(<ProjectProcesses id="shop" />, { language: "en" });
  const queue = within(await screen.findByRole("group", { name: "dev:queue" }));
  fireEvent.click(queue.getByRole("button", { name: "Stop" }));
  fireEvent.click(await queue.findByRole("button", { name: "Start" }));
  await queue.findByRole("button", { name: "Stop" });
  expect(calls).toEqual([
    ["stop_project_processes", { id: "shop", name: "dev:queue" }],
    ["start_project_processes", { id: "shop", name: "dev:queue" }],
  ]);
});
