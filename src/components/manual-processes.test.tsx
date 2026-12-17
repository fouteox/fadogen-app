import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { renderWithProviders } from "@/test/render";
import { ManualProcesses } from "./manual-processes";
import type { ManualProcess } from "@/bindings";

afterEach(() => clearMocks());

test("a manual process keeps its port and can be renamed and removed", async () => {
  let stored: ManualProcess[] = [];
  const writes: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "manual_processes") return stored;
    if (cmd === "project_processes") return [];
    writes.push(args);
    stored = cmd === "save_project_process" ? [(args as { process: ManualProcess }).process] : [];
    return null;
  });
  await renderWithProviders(<ManualProcesses id="app" />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Add process" }));
  function enter(label: string, value: string) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  enter("Process name", "web");
  enter("Command", "npm run dev");
  enter("Port", "3123");
  fireEvent.click(screen.getByLabelText("Serve on the project domain"));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  fireEvent.click(await screen.findByRole("button", { name: "Edit web" }));
  enter("Process name", "next");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  fireEvent.click(await screen.findByRole("button", { name: "Remove next" }));
  fireEvent.click(await screen.findByRole("button", { name: "Confirm removal" }));
  await waitFor(() =>
    expect(screen.queryByRole("button", { name: "Edit next" }) === null).toBe(true),
  );
  const process = { name: "web", command: "npm run dev", port: 3123, serves_domain: true };
  expect(writes).toEqual([
    { id: "app", previous: null, process },
    { id: "app", previous: "web", process: { ...process, name: "next" } },
    { id: "app", name: "next" },
  ]);
});

test("invalid process values stay editable and never reach the backend", async () => {
  const writes: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "manual_processes" || cmd === "project_processes") return [];
    writes.push([cmd, args]);
    return null;
  });
  await renderWithProviders(<ManualProcesses id="app" />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Add process" }));
  const name = screen.getByLabelText("Process name");
  const command = screen.getByLabelText("Command");
  const port = screen.getByLabelText("Port");
  const save = screen.getByRole("button", { name: "Save" });
  function rejected(field: HTMLElement, value: string) {
    fireEvent.change(field, { target: { value } });
    fireEvent.click(save);
    expect(document.activeElement === field).toBe(true);
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(field.getAttribute("aria-describedby")).toBe(screen.getByRole("alert").id);
  }
  rejected(name, "  ");
  rejected(name, " dev:server ");
  fireEvent.change(name, { target: { value: " web " } });
  rejected(command, "   ");
  fireEvent.change(command, { target: { value: " npm run dev " } });
  fireEvent.click(screen.getByLabelText("Serve on the project domain"));
  for (const value of ["", "0", "1e3", "80.5", "65536"]) rejected(port, value);
  expect(writes).toEqual([]);
  fireEvent.change(port, { target: { value: "65535" } });
  fireEvent.click(save);
  await screen.findByRole("button", { name: "Add process" });
  expect(writes).toEqual([
    [
      "save_project_process",
      {
        id: "app",
        previous: null,
        process: { name: "web", command: "npm run dev", port: 65535, serves_domain: true },
      },
    ],
  ]);
});
