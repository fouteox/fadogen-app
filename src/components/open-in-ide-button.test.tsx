import { afterEach, expect, test } from "bun:test";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands, type IdeInfo } from "@/bindings";
import { ideKeys, settingsKeys } from "@/lib/query-keys";
import { sent } from "@/test/calls";
import { renderWithProviders, testQueryClient } from "@/test/render";
import { SETTINGS } from "@/test/settings";
import { OpenInIdeButton } from "./open-in-ide-button";

afterEach(() => {
  cleanup();
  clearMocks();
});

const projectPath = "/test/shop & site";
const code: IdeInfo = { id: "vscode", displayName: "VS Code" };
const zed: IdeInfo = { id: "zed", displayName: "Zed" };

async function mount(cached: IdeInfo[] = []) {
  const client = testQueryClient();
  client.setQueryData(settingsKeys.all, { ...SETTINGS, preferredIde: code.id });
  client.setQueryData(ideKeys.installed(), cached);
  await renderWithProviders(<OpenInIdeButton projectPath={projectPath} />, { client });
}

async function openMenu() {
  const menu = await screen.findByRole("button", { name: "Open in Editor" });
  menu.focus();
  fireEvent.keyDown(menu, { key: "ArrowDown" });
}

test("every installed editor has a distinct brand mark in the menu and the shortcut uses the same mark", async () => {
  const editors: (IdeInfo & { fill: string })[] = [
    { ...code, fill: "#007ACC" },
    { ...zed, fill: "#084CCF" },
    { id: "vscodium", displayName: "VSCodium", fill: "#2F80ED" },
    { id: "cursor", displayName: "Cursor", fill: "#000000" },
    { id: "windsurf", displayName: "Windsurf", fill: "#0B100F" },
    { id: "sublimetext", displayName: "Sublime Text", fill: "#FF9800" },
    { id: "phpstorm", displayName: "PhpStorm", fill: "#000000" },
    { id: "webstorm", displayName: "WebStorm", fill: "#000000" },
    { id: "goland", displayName: "GoLand", fill: "#000000" },
    { id: "rustrover", displayName: "RustRover", fill: "#000000" },
    { id: "intellijidea", displayName: "IntelliJ IDEA", fill: "#000000" },
  ];
  mockCommands({ detectInstalledIdes: () => editors });
  await mount();
  const shortcut = await screen.findByRole("button", { name: "Open in VS Code" });
  await openMenu();
  await screen.findByRole("menuitem", { name: code.displayName });
  const marks = new Set<string>();
  for (const { displayName, fill, id } of editors) {
    const item = screen.getByRole("menuitem", { name: displayName });
    const mark = item.querySelector('svg[aria-hidden="true"]');
    expect(mark?.getAttribute("fill")).toBe(fill);
    if (fill === "#000000" || fill === "#0B100F") {
      expect(mark?.classList.contains("dark:bg-white")).toBe(true);
    }
    const path = mark?.querySelector("path")?.getAttribute("d");
    expect(path).toBeTruthy();
    if (path) marks.add(path);
    if (id === code.id) expect(shortcut.querySelector("path")?.getAttribute("d")).toBe(path);
  }
  expect(marks.size).toBe(editors.length);
});

test("discovery hides cached shortcuts and rescans the menu before a selection", async () => {
  const scan = Promise.withResolvers<IdeInfo[]>();
  let scans = 0;
  const { calls } = mockCommands({
    detectInstalledIdes: () => (++scans === 1 ? scan.promise : [zed]),
    openInIde: () => null,
    updateSettings: () => ({ ...SETTINGS, preferredIde: zed.id }),
  });
  await mount([code]);
  expect(screen.queryByRole("button", { name: "Open in VS Code" })).toBeNull();
  scan.resolve([code]);
  await screen.findByRole("button", { name: "Open in VS Code" });
  await openMenu();
  const item = await screen.findByRole("menuitem", { name: "Zed" });
  expect(screen.queryByRole("menuitem", { name: "VS Code" })).toBeNull();
  expect(screen.queryByRole("button", { name: "Open in VS Code" })).toBeNull();
  fireEvent.click(item);
  await screen.findByRole("button", { name: "Open in Zed" });
  expect(sent(calls, "openInIde")).toEqual([{ ide: zed.id, path: projectPath }]);
  await waitFor(() =>
    expect(sent(calls, "updateSettings")).toEqual([{ updates: { preferredIde: zed.id } }]),
  );
});

test("an editor removed after scanning is forgotten without changing the saved preference", async () => {
  let installed = [zed];
  const { calls } = mockCommands({
    detectInstalledIdes: () => installed,
    openInIde: () => {
      installed = [];
      throw { kind: "io", message: "Editor missing", args: {} };
    },
  });
  await mount([code]);
  await openMenu();
  fireEvent.click(await screen.findByRole("menuitem", { name: "Zed" }));
  await screen.findByText("No editor found");
  expect(screen.queryByRole("button", { name: "Open in Editor" })).toBeNull();
  expect(sent(calls, "updateSettings")).toEqual([]);
});
