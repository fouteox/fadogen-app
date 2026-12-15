import path from "node:path";
import { mkdtempSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { DatabaseSync } from "node:sqlite";

import { $, browser, expect } from "@wdio/globals";

import { SCREENSHOTS } from "../paths.ts";

// A first launch on a machine that never ran Fadogen, in the order a user
// meets it: the local certificate authority, the onboarding, then every
// screen of the sidebar. Each step leaves a numbered screenshot, uploaded by
// the workflow, so a reviewer sees the interface of each platform without
// running the app. The selectors read the English interface, which the
// runners' locale selects.

let shots = 0;

async function screenshot(name: string): Promise<void> {
  shots += 1;
  const file = `${String(shots).padStart(2, "0")}-${name}.png`;
  await browser.saveScreenshot(path.join(SCREENSHOTS, file));
}

/** The open dialog whose title holds `title`. */
function dialog(title: string) {
  return $(`[role="dialog"]*=${title}`);
}

/**
 * Waits for the dialog titled `title` to close after a gesture that runs a
 * backend command, and fails on the error the dialog shows instead.
 */
async function waitForDialogToClose(title: string, timeout: number): Promise<void> {
  await browser.waitUntil(
    async () => {
      const error = $('[role="dialog"] p.text-destructive');
      if (await error.isExisting()) {
        throw new Error(`${title}: ${await error.getText()}`);
      }
      return !(await dialog(title).isExisting());
    },
    { timeout, interval: 500, timeoutMsg: `${title} still open after ${timeout / 1000} s` },
  );
}

/**
 * Lets the screen titled `title` finish loading: its toolbar shows that
 * title, which the error fallback of a failed route never does, then the
 * spinners of its queries stop. A spinner that keeps turning, a status
 * being polled, does not fail the screen.
 */
async function settle(title: string): Promise<void> {
  const heading = $("main h1");
  await heading.waitForDisplayed();
  const shown = async () => (await heading.getText()).trim();
  await browser
    .waitUntil(async () => (await shown()) === title)
    .catch(async () => {
      throw new Error(`expected the ${title} screen, found "${await shown()}"`);
    });
  await browser
    .waitUntil(async () => !(await $("main .animate-spin").isExisting()), { timeout: 15_000 })
    .catch(() => undefined);
}

/**
 * Waits until the screen's content shows one of `markers`, texts a first
 * launch renders once the screen's queries answered: a screen whose title
 * came up over an empty body, or over a body still waiting on a read, never
 * reaches its screenshot.
 */
async function showsContent(title: string, markers: readonly string[]): Promise<void> {
  await browser.waitUntil(
    async () => {
      for (const marker of markers) {
        if (await $(`main*=${marker}`).isDisplayed()) return true;
      }
      return false;
    },
    { timeoutMsg: `the ${title} screen never showed ${markers.join(" or ")}` },
  );
}

/** The status the app reports for its local certificate authority. */
async function pkiStatus(): Promise<string> {
  // Runs in the webview, where the app's IPC bridge answers the command as
  // the dialog's own query does.
  const status: unknown = await browser.execute(async () => {
    const { __TAURI_INTERNALS__: tauri } = globalThis as unknown as {
      __TAURI_INTERNALS__: { invoke: (command: string) => Promise<{ status: string }> };
    };
    return (await tauri.invoke("get_pki_status")).status;
  });
  if (typeof status !== "string") throw new Error(`get_pki_status answered ${String(status)}`);
  return status;
}

// Every entry of the sidebar, in its order: the route it links to, the title
// its toolbar shows, and what its content shows on a first launch. Typesense
// and Garage have no native build on Windows, where their screens say so.
const SCREENS: ReadonlyArray<readonly [route: string, title: string, markers: readonly string[]]> =
  [
    ["/", "Dashboard", ["Services Status"]],
    ["/projects", "Projects", ["No Projects"]],
    ["/integrations", "Integrations", ["Cloudflare"]],
    ["/servers", "Servers", ["No servers"]],
    ["/php", "PHP", ["Composer"]],
    ["/js", "JavaScript", ["Vite+"]],
    ["/databases", "Databases", ["Local Database Servers"]],
    ["/caches", "Caches", ["Local Cache Servers"]],
    ["/reverb", "Reverb", ["Laravel Reverb"]],
    [
      "/typesense",
      "Typesense",
      ["Typesense Search Server", "Typesense has no native build on this system"],
    ],
    ["/garage", "Garage", ["Garage S3 Storage", "Garage has no native build on this system"]],
    ["/mail", "Mail", ["Logs"]],
    ["/settings", "Settings", ["App Behavior"]],
  ];

// The trust a first launch ends with. The webdriver build leaves the macOS
// User-domain trust to a real user, since no hosted runner can answer its
// authorization, so there the root stays to be installed: the suite says so
// rather than pass it as trusted.
const TRUSTED = process.platform !== "darwin";

describe("first launch", () => {
  it(
    TRUSTED
      ? "creates and trusts the local certificate authority"
      : "creates the local certificate authority, its trust left to a real user",
    async () => {
      const title = "SSL Certificate Setup";
      // Extraction of the bundled binaries comes first on a cold start.
      await dialog(title).waitForDisplayed({ timeout: 180_000 });
      await screenshot("certificate-authority");
      await dialog(title).$("button=Continue").click();
      // The trust store asks the OS for consent, which the workflow gives in
      // the user's stead on Linux and Windows.
      await waitForDialogToClose(title, 180_000);
      expect(await pkiStatus()).toBe(TRUSTED ? "Ready" : "NeedsInstallation");
    },
  );

  it("creates the user's identity and first team", async () => {
    await dialog("Welcome to Fadogen!").waitForDisplayed();
    await screenshot("welcome");
    await $("button*=I'm new").click();

    const name = $("#user-name");
    await name.waitForDisplayed();
    await name.setValue("End to end");
    await $("#confirm-backup").click();
    await screenshot("recovery-phrase");
    await dialog("Your recovery phrase").$("button=Continue").click();
    await waitForDialogToClose("Your recovery phrase", 60_000);
  });

  for (const [route, title, markers] of SCREENS) {
    it(`shows the ${title} screen`, async () => {
      await $(`[data-sidebar="menu-button"][href="${route}"]`).click();
      await browser.waitUntil(async () => new URL(await browser.getUrl()).pathname === route, {
        timeoutMsg: `the ${route} route never opened`,
      });
      await settle(title);
      await showsContent(title, markers);
      await expect($('[role="dialog"]')).not.toBeExisting();
      await screenshot(title.toLowerCase());
    });
  }

  it("adds a domain process on the project page and persists its port", async () => {
    // The native directory picker is outside WebDriver. Seed only the project
    // in the disposable debug profile, then use the real form and commands.
    const data =
      process.platform === "win32"
        ? process.env.LOCALAPPDATA
        : process.platform === "darwin"
          ? path.join(homedir(), "Library", "Application Support")
          : process.env.XDG_DATA_HOME || path.join(homedir(), ".local", "share");
    if (!data) throw new Error("Missing local data directory");
    const db = new DatabaseSync(path.join(data, "app.fadogen.app.dev", "data", "fadogen.db"), {
      timeout: 5000,
    });
    try {
      const now = new Date().toISOString();
      db.prepare(
        "INSERT INTO projects (id, name, path, local_url, server, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
      ).run(
        "manual-app",
        "manual-app",
        mkdtempSync(path.join(tmpdir(), "manual-app-")),
        "https://manual-app.dev.localhost",
        "custom",
        now,
        now,
      );
      await $('[data-sidebar="menu-button"][href="/projects"]').click();
      await settle("Projects");
      // A folder registration also announces the new row. Use the actual
      // project returned by the backend and keep the first-launch session.
      await browser.execute(async () => {
        const { __TAURI_INTERNALS__: tauri } = globalThis as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>;
          };
        };
        const project = await tauri.invoke("get_project", { id: "manual-app" });
        await tauri.invoke("plugin:event|emit", { event: "project:created", payload: { project } });
      });
      await showsContent("Projects", ["manual-app"]);
      await $('a[href="/projects/manual-app"]').click();
      await $("button=Add process").waitForDisplayed();
      await screenshot("project");
      await $("button=Add process").click();
      await $('input[name="name"]').setValue("web");
      await $('input[name="command"]').setValue("npm run dev");
      await $('input[name="port"]').setValue("3123");
      await $('input[name="domain"]').click();
      await screenshot("project-process");
      await $("form").$("button=Save").click();
      await $('button[aria-label="Edit web"]').waitForDisplayed();
      const saved = db.prepare("SELECT manual_port FROM projects WHERE id = ?").get("manual-app");
      await expect(saved?.manual_port).toBe(3123);
      await $('button[aria-label="Remove web"]').click();
      await $("button=Confirm removal").click();
      await $('button[aria-label="Edit web"]').waitForExist({ reverse: true });
    } finally {
      db.close();
    }
  });
});
