import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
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
