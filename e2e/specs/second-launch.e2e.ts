import { execFile } from "node:child_process";
import { promisify } from "node:util";

import { browser, expect } from "@wdio/globals";

import { APP_BINARY } from "../paths.ts";

// Closing the window leaves the app running in the tray, which a desktop may
// not even show. The gesture left to the user is to open Fadogen again.

interface TauriInternals {
  __TAURI_INTERNALS__: {
    invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>;
  };
}

async function windowIsVisible(): Promise<boolean> {
  if ((await browser.getWindowHandles()).length === 0) return false;
  const visible: unknown = await browser.execute(() =>
    (globalThis as unknown as TauriInternals).__TAURI_INTERNALS__.invoke(
      "plugin:window|is_visible",
      { label: "main" },
    ),
  );
  return visible === true;
}

async function closeTheWindow(): Promise<void> {
  if (process.platform === "linux") {
    // The window goes for good there, and WebdriverIO ends the session of an
    // app whose last window it closed itself: the page asks for it instead,
    // once the command has its answer.
    await browser.execute(() => {
      setTimeout(() => {
        void (globalThis as unknown as TauriInternals).__TAURI_INTERNALS__.invoke(
          "plugin:window|destroy",
          { label: "main" },
        );
      });
    });
  } else {
    await browser.closeWindow();
  }
}

describe("a second launch", () => {
  it("brings back the window of the running app", async function () {
    // On macOS the system hands the launch of a bundle to the running app,
    // and the suite drives a bare binary.
    if (process.platform === "darwin") this.skip();

    await browser.waitUntil(windowIsVisible, { timeoutMsg: "the app shows no window" });
    await closeTheWindow();
    await browser.waitUntil(async () => !(await windowIsVisible()), {
      timeoutMsg: "the window is still there",
    });

    // It ends by itself, without an error: the running app took over.
    await promisify(execFile)(APP_BINARY, { timeout: 30_000 });

    await browser.waitUntil(windowIsVisible, { timeoutMsg: "the window did not come back" });
    expect(await browser.getWindowHandles()).toHaveLength(1);
  });
});
