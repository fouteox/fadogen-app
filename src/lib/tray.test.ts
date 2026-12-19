import { afterEach, expect, test } from "bun:test";
import { clearMocks } from "@tauri-apps/api/mocks";
import { mockCommands } from "@/bindings";
import { mockPlugins } from "@/test/plugins";
import i18n from "@/i18n";
import { mockPlatform } from "@/test/platform";
import { updateTrayMenu } from "./tray";

let restore: () => void;

afterEach(async () => {
  clearMocks();
  restore();
  await i18n.changeLanguage("en");
});

test("macOS sends the translated menu labels on startup and after a language change", async () => {
  restore = mockPlatform("macos");
  const calls: unknown[] = [];
  mockCommands();
  mockPlugins({
    "plugin:event|emit": (args) => void calls.push(args),
  });
  await i18n.changeLanguage("en");
  await updateTrayMenu();
  await i18n.changeLanguage("fr");
  await updateTrayMenu();
  expect(calls).toEqual([
    { event: "tray-labels", payload: { show: "Show", quit: "Quit" } },
    { event: "tray-labels", payload: { show: "Afficher", quit: "Quitter" } },
  ]);
});

for (const os of ["windows", "linux"] as const) {
  test(`${os} installs the native tray menu before showing the icon`, async () => {
    restore = mockPlatform(os);
    const calls: unknown[] = [];
    mockCommands();
    mockPlugins({
      "plugin:tray|get_by_id": ({ id }) => (id === "main" ? 3 : null),
      "plugin:menu|new": () => [4, "tray"],
      "plugin:tray|set_menu": (args) => void calls.push(args),
      "plugin:tray|set_visible": (args) => void calls.push(args),
    });
    await updateTrayMenu();
    expect(calls).toEqual([
      { rid: 3, menu: [4, "Menu"] },
      { rid: 3, visible: true },
    ]);
  });
}
