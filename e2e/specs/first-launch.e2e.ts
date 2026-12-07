import path from "node:path";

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

// Every entry of the sidebar, in its order, by the route it links to and the
// title its toolbar shows.
const SCREENS: ReadonlyArray<readonly [route: string, title: string]> = [
  ["/", "Dashboard"],
  ["/projects", "Projects"],
  ["/integrations", "Integrations"],
  ["/servers", "Servers"],
  ["/php", "PHP"],
  ["/js", "JavaScript"],
  ["/databases", "Databases"],
  ["/caches", "Caches"],
  ["/reverb", "Reverb"],
  ["/typesense", "Typesense"],
  ["/garage", "Garage"],
  ["/mail", "Mail"],
  ["/settings", "Settings"],
];

describe("first launch", () => {
  it("trusts the local certificate authority", async () => {
    const title = "SSL Certificate Setup";
    // Extraction of the bundled binaries comes first on a cold start.
    await dialog(title).waitForDisplayed({ timeout: 180_000 });
    await screenshot("certificate-authority");
    await dialog(title).$("button=Continue").click();
    // The trust store asks the OS for consent, which the workflow gives in
    // the user's stead.
    await waitForDialogToClose(title, 180_000);
  });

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

  for (const [route, title] of SCREENS) {
    it(`shows the ${title} screen`, async () => {
      await $(`[data-sidebar="menu-button"][href="${route}"]`).click();
      await browser.waitUntil(async () => new URL(await browser.getUrl()).pathname === route, {
        timeoutMsg: `the ${route} route never opened`,
      });
      await settle(title);
      await expect($('[role="dialog"]')).not.toBeExisting();
      await screenshot(title.toLowerCase());
    });
  }
});
