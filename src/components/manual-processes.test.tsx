import { afterEach, expect, test } from "bun:test";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { listen } from "@tauri-apps/api/event";
import { mockCommands, type MockCommandsHandle } from "@/bindings";
import { mockPlatform } from "@/test/platform";
import { projectKeys } from "@/lib/query-keys";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { ManualProcesses } from "./manual-processes";
import type { ManualProcess, ProcessView } from "@/types";

let restorePlatform: (() => void) | undefined;
afterEach(() => {
  clearMocks();
  restorePlatform?.();
  restorePlatform = undefined;
});

/** The calls that change the processes, the reads left out. */
function writesOf({ calls }: MockCommandsHandle) {
  return calls.filter(
    ({ command }) => command !== "manualProcesses" && command !== "projectProcesses",
  );
}

test("a manual process keeps its port and can be renamed and removed", async () => {
  let stored: ManualProcess[] = [];
  const backend = mockCommands({
    manualProcesses: () => stored,
    projectProcesses: () => [],
    saveProjectProcess: ({ process: { port = null, ...process } }) => {
      stored = [{ ...process, port }];
      return null;
    },
    removeProjectProcess: () => {
      stored = [];
      return null;
    },
  });
  await renderWithProviders(<ManualProcesses id="app" />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Add process" }));
  function enter(label: string, value: string) {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  }
  enter("Process name", "web");
  enter("Command", "npm run dev");
  enter("Port · 1-65535", "3123");
  fireEvent.click(screen.getByLabelText("Serve on the project domain"));
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  fireEvent.click(await screen.findByRole("button", { name: "Edit web" }));
  enter("Process name", "next");
  fireEvent.click(screen.getByRole("button", { name: "Save" }));
  const remove = await screen.findByRole("button", { name: "Remove next" });
  expect(remove.getAttribute("aria-label")).toBe("Remove next");
  fireEvent.click(remove);
  fireEvent.click(await screen.findByRole("button", { name: "Confirm removal" }));
  await waitFor(() =>
    expect(screen.queryByRole("button", { name: "Edit next" }) === null).toBe(true),
  );
  const process = { name: "web", command: "npm run dev", port: 3123, serves_domain: true };
  expect(writesOf(backend)).toEqual([
    { command: "saveProjectProcess", args: { id: "app", previous: null, process } },
    {
      command: "saveProjectProcess",
      args: { id: "app", previous: "web", process: { ...process, name: "next" } },
    },
    { command: "removeProjectProcess", args: { id: "app", name: "next" } },
  ]);
});

test("process inputs use separate labels that activate their own controls", async () => {
  mockCommands({ manualProcesses: () => [], projectProcesses: () => [] });
  await renderWithProviders(<ManualProcesses id="app" add />, { language: "en" });
  for (const text of ["Process name", "Command", "Port · 1-65535", "Serve on the project domain"]) {
    const field = screen.getByLabelText<HTMLInputElement>(text);
    expect(field.id.length).toBeGreaterThan(0);
    expect(field.closest("label") === null).toBe(true);
    expect(field.labels?.[0]?.htmlFor).toBe(field.id);
  }
  const port = screen.getByLabelText<HTMLInputElement>("Port · 1-65535");
  expect(port.getAttribute("aria-required")).toBe("false");
  fireEvent.click(screen.getByText("Serve on the project domain"));
  for (const field of [
    screen.getByLabelText<HTMLInputElement>("Process name"),
    screen.getByLabelText<HTMLInputElement>("Command"),
    port,
  ]) {
    expect(field.getAttribute("aria-required")).toBe("true");
    expect(field.validity.valid).toBe(true);
    expect(field.hasAttribute("aria-invalid")).toBe(false);
  }
});

test("invalid process values stay editable and never reach the backend", async () => {
  restorePlatform = mockPlatform("macos");
  const backend = mockCommands({
    manualProcesses: () => [],
    projectProcesses: () => [],
    saveProjectProcess: () => null,
  });
  await renderWithProviders(<ManualProcesses id="app" />, { language: "en" });
  fireEvent.click(await screen.findByRole("button", { name: "Add process" }));
  const name = screen.getByLabelText("Process name");
  const command = screen.getByLabelText("Command");
  const port = screen.getByLabelText("Port · 1-65535");
  const save = screen.getByRole("button", { name: "Save" });
  const alert = screen.getByRole("alert");
  expect(alert.textContent).toBe("");
  expect(alert.getAttribute("aria-atomic")).toBe("true");
  function rejected(field: HTMLElement, value: string) {
    fireEvent.change(field, { target: { value } });
    save.focus();
    let describedOnFocus = false;
    field.addEventListener(
      "focus",
      () => {
        const description = field.getAttribute("aria-describedby");
        describedOnFocus = !!description && !!document.getElementById(description)?.textContent;
      },
      { once: true },
    );
    fireEvent.click(save);
    expect(describedOnFocus).toBe(true);
    expect(document.activeElement === field).toBe(true);
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(screen.getByRole("alert") === alert).toBe(true);
    if (field === port) {
      expect(alert.textContent).toBe("");
      expect(field.getAttribute("aria-describedby")).toBe(
        screen.getByText("Enter a whole number in the indicated range.").id,
      );
    } else {
      expect(field.getAttribute("aria-describedby")).toBe(alert.id);
    }
  }
  rejected(name, "  ");
  fireEvent.change(command, { target: { value: "npm run dev" } });
  expect(name.getAttribute("aria-invalid")).toBe("true");
  expect(screen.getByRole("alert").textContent).toBe("This field is required.");
  fireEvent.change(name, { target: { value: "dev:" } });
  expect(name.getAttribute("aria-invalid")).toBe("true");
  expect(screen.getByRole("alert").textContent).toContain("dev:");
  rejected(name, " dev:server ");
  fireEvent.change(name, { target: { value: " web " } });
  rejected(command, "   ");
  fireEvent.change(command, { target: { value: " npm run dev " } });
  fireEvent.click(screen.getByLabelText("Serve on the project domain"));
  for (const value of ["", "0", "1e3", "80.5", "65536"]) rejected(port, value);
  expect(writesOf(backend)).toEqual([]);
  fireEvent.change(port, { target: { value: "65535" } });
  expect(alert.textContent).toBe("");
  expect(port.hasAttribute("aria-describedby")).toBe(false);
  fireEvent.click(save);
  await screen.findByRole("button", { name: "Add process" });
  expect(writesOf(backend)).toEqual([
    {
      command: "saveProjectProcess",
      args: {
        id: "app",
        previous: null,
        process: { name: "web", command: "npm run dev", port: 65535, serves_domain: true },
      },
    },
  ]);
});

for (const os of ["linux", "macos", "windows"] as const) {
  test(`port validation on ${os} preserves the selection and only requests ATK on Linux`, async () => {
    restorePlatform = mockPlatform(os);
    const announcements: unknown[] = [];
    mockCommands({ manualProcesses: () => [], projectProcesses: () => [] });
    await listen("process:invalid-port", ({ event, payload }) => {
      announcements.push({ event, payload });
    });
    await renderWithProviders(<ManualProcesses id="app" add />, { language: "en" });
    fireEvent.change(screen.getByLabelText("Process name"), { target: { value: "web" } });
    fireEvent.change(screen.getByLabelText("Command"), { target: { value: "npm run dev" } });
    const port = screen.getByLabelText<HTMLInputElement>("Port · 1-65535");
    fireEvent.change(port, { target: { value: "65536" } });
    port.focus();
    port.setSelectionRange(2, 4);
    fireEvent.submit(port.form!);
    expect(document.activeElement === port).toBe(true);
    expect(port.selectionStart).toBe(2);
    expect(port.selectionEnd).toBe(4);
    const expected =
      os === "linux"
        ? [{ event: "process:invalid-port", payload: "Enter a whole number from 1 to 65535." }]
        : [];
    expect(announcements).toEqual(expected);
    const save = screen.getByRole("button", { name: "Save" });
    save.focus();
    fireEvent.click(save);
    expect(document.activeElement === port).toBe(true);
    expect(announcements).toEqual([...expected, ...expected]);
    const association = os === "linux" ? "aria-errormessage" : "aria-describedby";
    const instruction = document.getElementById(port.getAttribute(association)!);
    expect(instruction?.textContent).toBe(
      os === "linux"
        ? "Enter a whole number from 1 to 65535."
        : "Enter a whole number in the indicated range.",
    );
    expect(port.labels?.[0]?.textContent).toBe(os === "linux" ? "Port" : "Port · 1-65535");
    fireEvent.change(port, { target: { value: "65535" } });
    expect(port.hasAttribute(association)).toBe(false);
    expect(port.labels?.[0]?.textContent).toBe("Port · 1-65535");
  });
}

test("the active domain server is protected from a no-op save and a silent stop", async () => {
  const process: ManualProcess = {
    name: "web",
    command: "npm run dev",
    port: 3000,
    serves_domain: true,
  };
  const client = testQueryClient();
  client.setQueryData(projectKeys.manual("app"), [process]);
  client.setQueryData<ProcessView[]>(projectKeys.processes("app"), [
    { name: "web", status: { state: "running" }, output: ["ready"] },
  ]);
  const backend = mockCommands({
    projectProcesses: () => [],
    manualProcesses: () => [process],
    saveProjectProcess: () => null,
  });
  await renderWithProviders(<ManualProcesses id="app" />, { client });
  fireEvent.click(screen.getByRole("button", { name: "Edit web" }));
  const save = screen.getByRole("button", { name: "Save" });
  expect(save.hasAttribute("disabled")).toBe(true);
  fireEvent.change(screen.getByLabelText("Port · 1-65535"), { target: { value: "03000" } });
  expect(save.hasAttribute("disabled")).toBe(true);
  fireEvent.submit(save.closest("form")!);
  expect(screen.queryByRole("status") === null).toBe(true);
  fireEvent.change(screen.getByLabelText("Command"), { target: { value: "npm run preview" } });
  expect(screen.getByRole("status").textContent).toContain("project domain");
  const stop = screen.getByRole("button", { name: "Save and stop" });
  expect(stop.hasAttribute("disabled")).toBe(false);
  expect(writesOf(backend)).toEqual([]);
  fireEvent.click(stop);
  await screen.findByRole("button", { name: "Edit web" });
  expect(writesOf(backend)).toEqual([
    {
      command: "saveProjectProcess",
      args: { id: "app", previous: "web", process: { ...process, command: "npm run preview" } },
    },
  ]);
});

test("editing and removing from a long list restores the invoking row on cancel", async () => {
  const stored: ManualProcess[] = Array.from({ length: 20 }, (_, i) => ({
    name: `Équipe 日本語 ${i}`,
    command: "npm run dev",
    port: 3000 + i,
    serves_domain: false,
  }));
  mockCommands({ manualProcesses: () => stored, projectProcesses: () => [] });
  await renderWithProviders(<ManualProcesses id="app" />, { language: "fr" });
  for (const index of [0, 19]) {
    const name = stored[index].name;
    const edit = await screen.findByRole("button", { name: "Modifier " + name });
    fireEvent.click(edit);
    expect(document.activeElement === screen.getByLabelText("Nom du processus")).toBe(true);
    expect(screen.queryByRole("button", { name: "Ajouter un processus" }) === null).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Annuler" }));
    expect(document.activeElement === edit).toBe(true);
    const remove = screen.getByRole("button", { name: "Retirer " + name });
    fireEvent.click(remove);
    const cancel = screen.getByRole("button", { name: "Annuler" });
    expect(document.activeElement === cancel).toBe(true);
    expect(screen.queryByRole("button", { name: "Démarrer" }) === null).toBe(true);
    fireEvent.click(cancel);
    expect(document.activeElement === remove).toBe(true);
  }
});
