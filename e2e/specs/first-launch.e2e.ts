import path from "node:path";
import { existsSync, mkdtempSync, readFileSync } from "node:fs";
import { get } from "node:https";
import { json } from "node:stream/consumers";
import { homedir, tmpdir } from "node:os";
import { DatabaseSync } from "node:sqlite";

import { $, browser, expect } from "@wdio/globals";

import { IDENTITY_TEST, SCREENSHOTS } from "../paths.ts";
import { checkProcessKeyboard, checkProjectLayout } from "../project-interface.ts";

// A first launch on a machine that never ran Fadogen, in the order a user
// meets it: the local certificate authority, the onboarding, then every
// screen of the sidebar. Each step leaves a numbered screenshot, uploaded by
// the workflow, so a reviewer sees the interface of each platform without
// running the app. The selectors read the English interface, which the
// runners' locale selects.

function appDataDirectory() {
  const data =
    process.platform === "win32"
      ? process.env.LOCALAPPDATA
      : process.platform === "darwin"
        ? path.join(homedir(), "Library", "Application Support")
        : process.env.XDG_DATA_HOME || path.join(homedir(), ".local", "share");
  if (!data) throw new Error("Missing local data directory");
  return path.join(data, "app.fadogen.app.dev");
}

function projectDatabase() {
  // The native directory picker is outside WebDriver. Seed only the project
  // in the disposable debug profile, then use the real form and commands.
  return new DatabaseSync(path.join(appDataDirectory(), "data", "fadogen.db"), {
    timeout: 5000,
  });
}

// Use the disposable profile's CA even where the OS needs a user to trust it.
// Keep the browser's hostname for SNI, certificate verification and Caddy routing.
async function checkMailpit() {
  await $('button[aria-label="Open Mailpit"]').waitForEnabled();
  const data = appDataDirectory();
  expect(existsSync(path.join(data, "data", "mailpit", "mailpit.db"))).toBe(true);
  const inbox = await new Promise<unknown>((resolve, reject) => {
    get(
      {
        hostname: "127.0.0.1",
        servername: "mail.dev.localhost",
        headers: { Host: "mail.dev.localhost" },
        path: "/api/v1/messages",
        ca: readFileSync(path.join(data, "pki", "root.crt")),
        signal: AbortSignal.timeout(10000),
      },
      (response) => {
        if (response.statusCode !== 200) {
          response.resume();
          reject(new Error(`Mailpit returned HTTP ${response.statusCode}`));
          return;
        }
        resolve(json(response));
      },
    ).on("error", reject);
  });
  expect(inbox).toHaveProperty("messages");
}

async function registerProject(db: DatabaseSync, id: string, server: string) {
  const now = new Date().toISOString();
  db.prepare(
    "INSERT INTO projects (id, name, path, local_url, server, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
  ).run(
    id,
    id,
    mkdtempSync(path.join(tmpdir(), `${id}-`)),
    `https://${id}.dev.localhost`,
    server,
    now,
    now,
  );
  await $('[data-sidebar="menu-button"][href="/projects"]').click();
  await settle("Projects");
  // A folder registration also announces the new row. Use the actual
  // project returned by the backend and keep the first-launch session.
  await browser.execute(async (id: string) => {
    const { __TAURI_INTERNALS__: tauri } = globalThis as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (command: string, args: Record<string, unknown>) => Promise<unknown>;
      };
    };
    const project = await tauri.invoke("get_project", { id });
    await tauri.invoke("plugin:event|emit", { event: "project:created", payload: { project } });
  }, id);
}

let shots = 0;

async function webviewCheck(script: string): Promise<boolean> {
  const result: unknown = await browser.execute(script);
  if (typeof result !== "boolean") throw new Error("Expected a boolean from the WebView");
  return result;
}

// A system prompt may keep the runner's WebView in the background.
// Deliver focusout explicitly if there is no native focus to move.
async function leaveField(id: "acme-email" | "port") {
  const background = await webviewCheck(`
    const input = document.getElementById('${id}');
    if (!document.hasFocus()) {
      input.dispatchEvent(new FocusEvent('focusout', {bubbles:true}));
      return true;
    }
    input.focus();
    input.blur();
    return false;
  `);
  if (background) console.info("Synthetic focusout for " + id + " in background WebView");
}

async function waitForAnimations(name: string): Promise<void> {
  // Avoid capturing a closing menu or a button halfway through a color transition.
  // Continuous activity indicators need not stop before a screenshot.
  await browser.waitUntil(
    () =>
      webviewCheck(`
    return !document.getAnimations().some(animation =>
      animation.playState === 'running' && Number.isFinite(animation.effect?.getComputedTiming().endTime)
    );
  `),
    { timeout: 5000, interval: 100, timeoutMsg: "Unsettled animation before " + name },
  );
}

async function screenshot(name: string): Promise<void> {
  await waitForAnimations(name);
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
    ["/rust", "Rust", ["No Rust projects"]],
    ["/go", "Go", ["No Go projects"]],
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

  it(IDENTITY_TEST, async () => {
    await dialog("Welcome to Fadogen!").waitForDisplayed();
    // Check that the packaged webview can decode the SVG without waiting for the animation.
    const logo = $('[role="dialog"] img');
    await logo.waitForDisplayed();
    await browser.waitUntil(async () => Number(await logo.getProperty("naturalWidth")) > 0, {
      timeoutMsg: "The welcome logo did not load",
    });
    await screenshot("welcome");
    await $("button*=I'm new").click();

    const name = $("#user-name");
    await name.waitForDisplayed();
    const proceed = $('[role="dialog"]').$("button=Continue");
    await expect(proceed).toBeDisabled();
    await name.setValue("End to end");
    await expect(proceed).toBeDisabled();
    await $("#confirm-backup").click();
    // Keep recovery words out of the public workflow artifacts.
    await expect(proceed).toBeEnabled();
    await proceed.click();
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
      if (route === "/mail") await checkMailpit();
      await expect($('[role="dialog"]')).not.toBeExisting();
      await screenshot(title.toLowerCase());
    });
  }

  it("persists French and English through the native settings command", async () => {
    for (const [label, option, title, language] of [
      ["Language", "Français", "Paramètres", "fr"],
      ["Langue", "English", "Settings", "en"],
    ] as const) {
      const trigger = $(`[role="combobox"][aria-label="${label}"]`);
      await trigger.waitForEnabled();
      await trigger.click();
      const choice = $(`[role="option"]*=${option}`);
      await choice.waitForDisplayed();
      await choice.click();
      await settle(title);
      const saved = await browser.execute(async () => {
        const { __TAURI_INTERNALS__: tauri } = globalThis as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (command: string) => Promise<{ language: string | null }>;
          };
        };
        return (await tauri.invoke("get_settings")).language;
      });
      expect(saved).toBe(language);
      // A repository with no published update manifest cannot answer the
      // updater check. When that happens the alert must follow the UI locale.
      const updateTitle = language === "fr" ? "Mises à jour" : "App Updates";
      const error: unknown = await browser.execute(`
        const card = [...document.querySelectorAll('main [data-slot="card"]')].find(
          item => item.querySelector('[data-slot="card-title"]')?.textContent.trim() === '${updateTitle}'
        );
        if (!card) throw new Error('Missing update card');
        return card.querySelector('[role="alert"]')?.textContent.trim() ?? null;
      `);
      if (error !== null) {
        expect(error).toBe(
          language === "fr"
            ? "Impossible de vérifier les mises à jour. Réessayez plus tard."
            : "Could not check for updates. Please try again later.",
        );
        console.info("Verified localized update alert: " + language);
      }
      await screenshot("settings-" + language);
    }
  });

  it("rejects a malformed ACME email before saving it in the disposable profile", async () => {
    const email = $("#acme-email");
    await browser.execute("document.getElementById('acme-email').scrollIntoView({block:'center'})");
    await email.setValue("invalid");
    await leaveField("acme-email");
    await $("#acme-email-error").waitForDisplayed();
    expect(await email.getAttribute("aria-describedby")).toBe("acme-email-error");
    const savedEmail = async (): Promise<unknown> =>
      browser.execute(async () => {
        const { __TAURI_INTERNALS__: tauri } = globalThis as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (command: string) => Promise<{ acmeEmail: string | null }>;
          };
        };
        return (await tauri.invoke("get_settings")).acmeEmail;
      });
    expect(await savedEmail()).toBe(null);
    const address = "native-test@example.com";
    await email.setValue(address);
    await leaveField("acme-email");
    await browser.waitUntil(async () => (await savedEmail()) === address);
    await $("#acme-email-error").waitForExist({ reverse: true });
    await screenshot("settings-acme");
  });

  it("focuses the first error when creating an empty project", async () => {
    await $('[data-sidebar="menu-button"][href="/projects"]').click();
    await settle("Projects");
    await $('a[href="/projects/new"]').click();
    const create = $('button[form="new-project"]');
    await create.waitForDisplayed();
    await create.waitForEnabled();
    await create.click();
    await $("#project-name-error").waitForDisplayed();
    // A native system prompt can own the window focus. Check where the
    // app put focus inside its document independently from CSS :focus.
    const foreground = await webviewCheck("return document.hasFocus()");
    console.info("Project form WebView foreground: " + foreground);
    await browser.waitUntil(
      () =>
        webviewCheck(`
      const first = document.querySelector('#new-project [aria-invalid="true"]');
      const message = document.getElementById(first?.getAttribute('aria-describedby'));
      return !!first && first === document.activeElement && !!message?.textContent.trim();
    `),
      { timeout: 10000, timeoutMsg: "First invalid field is not active or lacks a description" },
    );
    await screenshot("project-validation");
  });

  it("rejects an invalid port and scrolls both ways in a constrained database list", async () => {
    await $('[data-sidebar="menu-button"][href="/databases"]').click();
    await settle("Databases");
    await $("button=Add Database").click();
    const trigger = $("#service-version");
    await trigger.waitForDisplayed();
    const port = $("#service-port");
    await browser.waitUntil(async () => Number(await port.getValue()) > 0);
    await port.setValue("65536");
    await $('#service-port[aria-invalid="true"]').waitForExist();
    await $('#service-port-error [role="alert"]').waitForDisplayed();
    await expect($('[role="dialog"] button[type="submit"]')).toBeDisabled();
    await screenshot("invalid-port");

    // Constrain the real list before the popup measures it. Keep the options,
    // layout engine, scroll offsets and Base UI handlers intact.
    await browser.execute(`
      const style = document.createElement('style');
      style.id = 'e2e-list-height';
      style.textContent = '[data-slot="select-content"], [data-slot="select-content"] [role="listbox"] {max-height: 120px !important; overflow-y: auto !important;}';
      document.head.append(style);
    `);
    try {
      await trigger.click();
      await $('[role="listbox"]').waitForDisplayed();
      const last = await browser.execute<string, []>(`
        const list = document.querySelector('[role="listbox"]');
        if (list.scrollHeight <= list.clientHeight) throw new Error('Database list does not overflow');
        return [...list.querySelectorAll('[role="option"]')].at(-1).textContent.trim();
      `);
      for (const direction of ["down", "up"]) {
        const arrow = `[data-slot="select-scroll-${direction}-button"]`;
        await $(arrow).waitForDisplayed();
        await screenshot("database-scroll-" + direction);
        // The embedded driver does not provide a physical pointer. Dispatch
        // motion inside the WebView and observe scrolling without setting it.
        await browser.execute(`
          const arrow = document.querySelector('${arrow}');
          const move = new MouseEvent('mousemove', {bubbles:true});
          Object.defineProperty(move, 'movementY', {value: ${direction === "up" ? -1 : 1}});
          arrow.dispatchEvent(move);
        `);
        await browser.waitUntil(
          async () =>
            webviewCheck(`
          const list = document.querySelector('[role="listbox"]');
          return list !== null && Math.abs(list.scrollTop - (${direction === "up" ? "0" : "list.scrollHeight - list.clientHeight"})) <= 1;
        `),
          { timeout: 10000, timeoutMsg: "List never scrolled " + direction },
        );
        await $(arrow).waitForDisplayed({ reverse: true });
      }
      await browser.execute(`
        const list = document.querySelector('[role="listbox"]');
        list.querySelector('[role="option"]').focus();
        document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {key:'End',code:'End',bubbles:true,cancelable:true}));
      `);
      await browser.waitUntil(
        async () =>
          webviewCheck(`
        return document.activeElement === [...document.querySelectorAll('[role="listbox"] [role="option"]')].at(-1);
      `),
        { timeout: 5000, timeoutMsg: "End did not focus the last option" },
      );
      await browser.execute(`
        const item = document.activeElement;
        for (const type of ['keydown', 'keyup']) item.dispatchEvent(new KeyboardEvent(type, {key:'Enter',code:'Enter',bubbles:true,cancelable:true}));
      `);
      // A closed popup can still have a mounted list. Check the user-facing state.
      await $('#service-version[aria-expanded="false"]').waitForExist({ timeout: 5000 });
      await $('[data-slot="select-content"] [role="listbox"]').waitForDisplayed({
        reverse: true,
        timeout: 5000,
      });
      // The trigger also contains the decorative arrow, hidden from assistive technology.
      const selected = $('#service-version [data-slot="select-value"]');
      expect((await selected.getText()).trim()).toBe(last);
      await screenshot("database-selected");
    } finally {
      await browser.execute("document.getElementById('e2e-list-height')?.remove()");
    }
    await $("button=Cancel").click();
    await $('[role="dialog"]').waitForExist({ reverse: true });
    await $("button=Add Database").waitForDisplayed();
  });

  it("switches SSH authentication and cancels without contacting a server", async () => {
    await $('[data-sidebar="menu-button"][href="/servers"]').click();
    await settle("Servers");
    await $("button=Add server").click();
    const custom = $("button*=Custom SSH");
    await custom.waitForDisplayed();
    await expect($("button*=Cloud provider")).toBeDisabled();
    await custom.click();
    const password = $("button=Password");
    await password.waitForDisplayed();
    await password.click();
    await $('input[name="password"][type="password"]').waitForExist();
    await $('input[name="sudoPassword"][type="password"]').waitForExist();
    expect(await password.getAttribute("aria-pressed")).toBe("true");
    const port = $('input[name="port"]');
    await port.setValue("65536");
    await leaveField("port");
    await $('input[name="port"][aria-invalid="true"]').waitForExist();
    await screenshot("ssh-invalid-port");
    await $("button=SSH agent").click();
    await $('input[name="password"]').waitForExist({ reverse: true });
    await $("button=Cancel").click();
    await $('[role="dialog"]').waitForExist({ reverse: true });
    await showsContent("Servers", ["No servers"]);
  });

  for (const language of ["Rust", "Go"]) {
    it(`keeps the ${language} project and setup action visible at double text size`, async () => {
      const slug = language.toLowerCase();
      const db = projectDatabase();
      try {
        await registerProject(db, `${slug}-app`, `laravel-${slug}`);
        await showsContent("Projects", [`${slug}-app`]);
      } finally {
        db.close();
      }
      await $(`[data-sidebar="menu-button"][href="/${slug}"]`).click();
      await settle(language);
      await showsContent(language, [`Prepare ${language}`]);
      await browser.execute(`
        const style = document.createElement('style');
        style.id = 'e2e-toolchain';
        style.textContent = 'html {font-size: 200% !important}';
        document.head.append(style);
      `);
      try {
        // The sidebar finishes resizing after the text scale changes. Wait for
        // it to settle before aligning the row, especially on WebView2.
        await waitForAnimations(slug);
        await browser.execute(`
          const row = document.querySelector('main li button[aria-describedby]').closest('li');
          row.scrollIntoView({block: "center", behavior: "instant"});
        `);
        await screenshot(slug + "-projects-text-200");
        const readable = await webviewCheck(`
          const action = document.querySelector('main li button[aria-describedby]');
          const row = action.closest('li');
          const link = row.querySelector('a');
          const label = document.getElementById(action.getAttribute('aria-describedby'));
          const visible = el => {
            const box = el.getBoundingClientRect();
            return box.width >= 24 && box.height >= 24 && box.left >= -1 && box.right <= innerWidth+1 &&
              box.top >= -1 && box.bottom <= innerHeight+1 &&
              el.contains(document.elementFromPoint(box.left + box.width/2, box.top + box.height/2));
          };
          return label.textContent === '${slug}-app' && label.scrollWidth <= label.clientWidth + 1
            && action.textContent.trim() === 'Prepare ${language}' && action.scrollWidth <= action.clientWidth + 1
            && row.scrollWidth <= row.clientWidth + 1 && visible(link) && visible(action)
            && link.getBoundingClientRect().bottom <= action.getBoundingClientRect().top + 1;
        `);
        expect(readable).toBe(true);
      } finally {
        await browser.execute("document.getElementById('e2e-toolchain')?.remove()");
      }
    });
  }

  it("adds a domain process on the project page and persists its port", async () => {
    const db = projectDatabase();
    try {
      await registerProject(db, "manual-app", "custom");
      await showsContent("Projects", ["manual-app"]);
      const separateTargets = () =>
        webviewCheck(`
          const rows = [...document.querySelectorAll('li[data-project]')];
          const separate = (a, b) => a.right <= b.left + 1 || a.bottom <= b.top + 1;
          return rows.length > 0 && rows.every(row => {
            const project = row.querySelector('[data-target="project"]');
            const logo = project.querySelector('svg[role="img"]').getBoundingClientRect();
            const name = project.querySelector('strong').getBoundingClientRect();
            const status = row.querySelector('[data-target="development"]').getBoundingClientRect();
            const action = row.querySelector('button, [data-target="details"]').getBoundingClientRect();
            return logo.width >= 24 && Math.abs(logo.width - logo.height) <= 1
              && logo.right < name.left && separate(project.getBoundingClientRect(), status)
              && separate(status, action);
          });
        `);
      expect(await separateTargets()).toBe(true);
      // At the minimum window width the fixed action column used to hide
      // both the project name and the address when text was enlarged.
      await browser.execute(`
        const style = document.createElement('style');
        style.id = 'e2e-large-list';
        style.textContent = 'html {font-size: 200% !important}';
        document.head.append(style);
      `);
      try {
        await screenshot("project-list-text-200");
        expect(await separateTargets()).toBe(true);
        const readable = await webviewCheck(`
          const row = document.querySelector('[data-project="manual-app"]');
          const project = row.querySelector('[data-target="project"]');
          const name = project.querySelector('strong');
          const address = project.querySelector('[title="https://manual-app.dev.localhost"]');
          return name.textContent === 'manual-app' && name.clientWidth >= name.scrollWidth
            && address.clientWidth >= 120 && row.scrollWidth <= row.clientWidth + 1;
        `);
        expect(readable).toBe(true);
      } finally {
        await browser.execute("document.getElementById('e2e-large-list')?.remove()");
      }
      await $('a[href="/projects/manual-app"]').click();
      const manage = 'button[aria-label="Manage processes"]:not(:disabled)';
      await $(manage).waitForDisplayed();
      await screenshot("project");
      await $(manage).click();
      await $('input[name="name"]').waitForDisplayed();
      await $('input[name="name"]').setValue("web");
      await $('input[name="command"]').setValue("npm run dev");
      await $('input[name="domain"]').click();
      await $("form").$("button=Save").click();
      await $('input[name="port"][aria-invalid="true"]').waitForExist();
      await browser.waitUntil(
        () =>
          webviewCheck(`
          const port = document.activeElement;
          if (${process.platform === "linux"}) {
            const error = document.getElementById(port.getAttribute('aria-errormessage'));
            return port.matches('input[name="port"]') && port.labels[0]?.textContent.trim() === 'Port'
              && error?.textContent.trim() === 'Enter a whole number from 1 to 65535.';
          }
          const error = document.getElementById(port.getAttribute('aria-describedby'));
          return port.matches('input[name="port"]') && port.labels[0]?.textContent.trim() === 'Port · 1-65535'
            && error?.textContent.trim() === 'Enter a whole number in the indicated range.';
        `),
        { timeout: 5000, timeoutMsg: "Invalid port must receive focus and describe its error" },
      );
      await screenshot("project-invalid-port");
      await $('input[name="port"]').setValue("3123");
      await screenshot("project-process");
      await $("form").$("button=Save").click();
      await $('[role="dialog"]').waitForExist({ reverse: true });
      await checkProjectLayout(screenshot);
      await browser.execute(`document.querySelector('${manage}').focus()`);
      await $(manage).click();
      await $('button[aria-label="Edit web"]').waitForDisplayed();
      await checkProcessKeyboard(screenshot);
      await $(manage).click();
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
