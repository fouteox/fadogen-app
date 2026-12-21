import { spawnSync } from "node:child_process";
import { mkdirSync } from "node:fs";
import path from "node:path";

import type { TauriCapabilities } from "@wdio/tauri-service";

import { APP_BINARY, IDENTITY_TEST, LOGS, ROOT, SCREENSHOTS } from "./paths.ts";

// A first launch writes the data directory of the debug identifier, the OS
// credential store, the trust store and the shell startup files of the user
// who runs it. The suite does all of that for real, so it only runs where the
// machine is thrown away afterwards, a CI runner.
if (process.env.FADOGEN_DISPOSABLE_E2E !== "1") {
  throw new Error(
    "The end-to-end suite changes this user's data, credentials and trust store: " +
      "run it on a disposable machine with FADOGEN_DISPOSABLE_E2E=1.",
  );
}

mkdirSync(SCREENSHOTS, { recursive: true });
mkdirSync(LOGS, { recursive: true });

const app: TauriCapabilities = {
  browserName: "tauri",
  "tauri:options": { application: APP_BINARY },
  "wdio:tauriServiceOptions": {
    // The WebDriver server the app embeds through tauri-plugin-wdio-webdriver,
    // the same on the three platforms: WKWebView has no other one, and it
    // spares Linux and Windows a driver to install and to match against
    // the system webview.
    driverProvider: "embedded",
    // The app's own log, on standard output, beside the WebDriver log.
    captureBackendLogs: true,
    logDir: LOGS,
    // A cold debug build extracts its bundled binaries before it serves
    // anything.
    startTimeout: 180_000,
  },
};

/**
 * Saves the whole desktop beside the webview's screenshot, where Windows and
 * macOS raise their consent dialogs, which a WebDriver screenshot never
 * shows. The Linux suite runs under a virtual X server with no such dialog.
 */
function captureDesktop(file: string): void {
  const capture =
    process.platform === "win32"
      ? spawnSync(
          "pwsh",
          ["-NoProfile", "-File", path.join(ROOT, "e2e", "capture-desktop.ps1"), "-Path", file],
          { stdio: "inherit", timeout: 30_000 },
        )
      : process.platform === "darwin"
        ? spawnSync("screencapture", ["-x", file], { stdio: "inherit", timeout: 30_000 })
        : undefined;
  if (capture?.error) console.warn(`desktop not captured: ${capture.error.message}`);
}

export const config: WebdriverIO.Config = {
  runner: "local",
  specs: ["./specs/**/*.e2e.ts"],
  // One app, one data directory: the specs follow each other in one session.
  maxInstances: 1,
  capabilities: [app],
  services: ["@wdio/tauri-service"],
  framework: "mocha",
  // The tests follow a first launch, each step building on the one before:
  // past the first failure the rest only repeat it, a minute each, so Mocha
  // stops there.
  mochaOpts: { ui: "bdd", timeout: 10 * 60_000, bail: true },
  reporters: ["spec"],
  outputDir: LOGS,
  logLevel: "info",
  waitforTimeout: 60_000,
  // The app has one window. Switching to it explicitly stops the service from
  // looking for the focused window before each command, a lookup that goes
  // through the global Tauri API the app does not expose and costs ten
  // seconds a command before it gives up.
  before: async () => {
    await browser.switchToWindow(await browser.getWindowHandle());
  },
  afterTest: async (test, _context, result) => {
    if (!result.passed && !test.title.includes(IDENTITY_TEST)) {
      const name = test.title.replace(/[^a-z0-9]+/gi, "-").toLowerCase();
      await browser.saveScreenshot(path.join(SCREENSHOTS, `failed-${name}.png`));
      captureDesktop(path.join(SCREENSHOTS, `failed-${name}-desktop.png`));
    }
  },
};
