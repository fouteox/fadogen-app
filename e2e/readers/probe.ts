import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";

import { $, browser } from "@wdio/globals";

import { OUTPUT } from "../paths.ts";

const linux = process.platform === "linux";
const windows = process.platform === "win32";
const quiet = { windowsHide: true, stdio: "ignore" } as const;
const powershell = ["-NoProfile", "-NonInteractive", "-STA"];
const target = `
  const button = document.querySelector('main button[aria-label="Manage processes"]:not(:disabled)');
  if (location.pathname !== '/projects/manual-app' ||
      document.querySelector("main h1")?.textContent.trim() !== "manual-app" ||
      !button?.getClientRects().length || document.querySelector('[role="dialog"]')) return false;
`;

function nativeButton() {
  const script = (name: string) => path.join(import.meta.dirname, name);
  const [command, ...args] = linux
    ? ["/usr/bin/python3", "-B", script("atspi.py")]
    : windows
      ? ["powershell.exe", ...powershell, "-File", script("uia.ps1")]
      : ["swift", script("ax.swift")];
  const result = spawnSync(command, args, { windowsHide: true, timeout: 45_000, encoding: "utf8" });
  if (!windows) console.info("AX role counts", result.stderr?.slice(-500));
  const status = result.stdout?.trim();
  if (linux && result.status === 0 && /^(found|focused)(-[a-z ]+)?$/.test(status)) return status;
  return result.status === 0 &&
    ["focused", "found", "no-match", "no-window", "not-authorized", "no-focused-element"].includes(
      status,
    )
    ? status
    : "unavailable";
}

// NV Access publishes this digest at https://www.nvaccess.org/post/nvda-2026-3-2/.
// The installer creates a portable copy in a fresh directory without launching the reader.
async function portableNvda(dir: string) {
  const response = await fetch(
    "https://download.nvaccess.org/releases/2026.3.2/nvda_2026.3.2.exe",
    {
      signal: AbortSignal.timeout(45_000),
    },
  );
  if (!response.ok) return "download-failed";
  const bytes = Buffer.from(await response.arrayBuffer());
  const digest = createHash("sha256").update(bytes).digest("hex");
  if (digest !== "daf2abfe6f94ba4cb842d39f1a65224a6c6954ad1cb965332d554b70169bd13e")
    return "digest-mismatch";

  const setup = path.join(dir, "nvda_2026.3.2.exe");
  writeFileSync(setup, bytes, { flag: "wx" });
  const copy = spawnSync(
    setup,
    ["--create-portable-silent", "--portable-path", path.join(dir, "nvda")],
    {
      ...quiet,
      timeout: 90_000,
    },
  );
  if (copy.status !== 0) return "portable-copy-failed";
  const check = spawnSync(path.join(dir, "nvda", "nvda.exe"), ["--check-running"], {
    ...quiet,
    timeout: 15_000,
  });
  return check.status === 1 ? "ready" : "not-idle";
}

// Only the runner's desktop receives Tab, after checking foreground focus in the WebView.
// The embedded driver's own key command dispatches synthetic events.
async function moveFocus(checkpoint: () => void) {
  if (
    (linux || windows) &&
    (await browser.execute(
      target +
        `
    if (!document.hasFocus()) return false;
    const stops = [...document.querySelectorAll('button,a[href],input,select,textarea,[tabindex]')]
      .filter(el => el.tabIndex >= 0 && !el.matches(':disabled') && el.getClientRects().length);
    const previous = stops[stops.indexOf(button) - 1];
    if (!previous) return false;
    previous.focus();
    return document.activeElement === previous && document.hasFocus();
  `,
    ))
  ) {
    await delay(800);
    if (
      await browser.execute(
        target + "return document.hasFocus() && document.activeElement !== button;",
      )
    ) {
      const [command, ...args] = linux
        ? ["xdotool", "key", "Tab"]
        : [
            "powershell.exe",
            ...powershell,
            "-Command",
            "Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('{TAB}')",
          ];
      checkpoint();
      const tab = spawnSync(command, args, { ...quiet, timeout: 10_000 });
      await delay(800);
      if (
        tab.status === 0 &&
        (await browser.execute(
          target + "return document.hasFocus() && document.activeElement === button;",
        ))
      ) {
        return "native-tab";
      }
    }
  }
  checkpoint();
  return (await browser.execute(
    target + "button.focus(); return document.hasFocus() && document.activeElement === button;",
  ))
    ? "dom-focus"
    : "no-focus";
}

export async function probeReaders() {
  const env = process.env;
  if (
    env.FADOGEN_DISPOSABLE_E2E !== "1" ||
    env.FADOGEN_E2E_READERS !== "1" ||
    env.GITHUB_EVENT_NAME !== "workflow_dispatch" ||
    env.GITHUB_REF !== "refs/heads/codex/edge-readers" ||
    env.RUNNER_ENVIRONMENT !== "github-hosted" ||
    !(await browser.execute(target + "return true;"))
  ) {
    throw new Error("Reader diagnostic restricted to manual-app on the disposable audit branch");
  }

  // Raw reader logs stay in a private temporary directory outside the uploaded artifacts.
  const dir = mkdtempSync(path.join(tmpdir(), "fadogen-reader-"));
  const file = path.join(dir, "speech.log");
  const nvda = path.join(dir, "nvda", "nvda.exe");
  const reader = linux ? "Orca" : windows && env.RUNNER_ARCH === "X64" ? "NVDA" : "none";
  const report: Record<string, string> = {
    reader,
    status: "native-only",
    focus: "not-tested",
    nativeApi: linux ? "AT-SPI" : windows ? "UIA" : "AX",
    nativeButton: "not-tested",
    speechSequence: "not-tested",
  };

  const mac = process.platform === "darwin";
  const voice = (op: string) =>
    spawnSync("swift", [path.join(import.meta.dirname, "voice.swift"), op], {
      timeout: 45000,
      encoding: "utf8",
    }).stdout?.trim() || "unavailable";
  const dialogFirst = linux && env.ORCA_DIALOG === "1";
  let restore = false;
  let child: ReturnType<typeof spawn> | undefined;
  try {
    if (mac) {
      report.reader = "VoiceOver";
      report.status = voice("begin");
      restore = report.status === "requested";
      if (restore) {
        await delay(5000);
        const selection = voice("select");
        await delay(1500);
        report.status = selection + "/" + voice("check");
      }
    }
    if (reader !== "none") {
      report.status = linux ? "ready" : await portableNvda(dir).catch(() => "setup-failed");
      if (report.status === "ready" && (await browser.execute(target + "return true;"))) {
        if (dialogFirst) {
          await $('button[aria-label="Manage processes"]').click();
          await $('input[name="name"]').waitForDisplayed();
          await delay(800);
        }
        child = linux
          ? spawn("orca", ["--replace", "--debug-file", file], {
              ...quiet,
              env: { ...process.env, PYTHONUNBUFFERED: "1" },
            })
          : spawn(
              nvda,
              [
                "--minimal",
                "--disable-addons",
                "--config-path",
                path.join(dir, "profile"),
                "--log-file",
                file,
                "--log-level",
                "12",
              ],
              quiet,
            );
        child.on("error", () => {
          report.status = "launch-failed";
        });
        child.unref();
        await delay(8_000);
        if (report.status === "ready") {
          report.status =
            child.exitCode !== null ? "exited" : existsSync(file) ? "logging" : "no-log";
        }
      }
    }
    if (linux) {
      const match = spawnSync("xdotool", ["search", "--onlyvisible", "--name", "^Fadogen$"], {
        encoding: "utf8",
        timeout: 5000,
      });
      const win = match.stdout?.trim().split("\n")[0];
      if (win && /^\d+$/.test(win)) {
        spawnSync("xdotool", ["windowminimize", win], { ...quiet, timeout: 5000 });
        await delay(700);
        spawnSync("xdotool", ["windowactivate", "--sync", win], { ...quiet, timeout: 5000 });
        spawnSync("xdotool", ["windowfocus", win], { ...quiet, timeout: 5000 });
        await delay(800);
      }
    }
    if (linux) {
      await browser.execute(
        `const button=document.querySelector('button[aria-label="Manage processes"]');
        if(location.pathname!=='/projects/manual-app')return false;
        window.probe=[];
        const track=e=>{
          const el=e.target;
          if(location.pathname!=='/projects/manual-app')return;
          if(el===button)window.probe.push('manager');
          if(el.closest('[role=dialog]')){
            if(['name','command','port','domain'].includes(el.name))window.probe.push(el.name+(el.ariaInvalid==='true'?' invalid':''));
            if(el.matches('button[type=submit]'))window.probe.push('save');
          }
          if(window.probe.length)window.__TAURI_INTERNALS__.invoke("plugin:log|log",{level:3,message:"Probe focus "+window.probe.at(-1),keyValues:{}}).catch(()=>{});
        };
        document.addEventListener('focusin',track,true);
        window.finishProbe=()=>{document.removeEventListener('focusin',track,true);return window.probe.join(' > ')};
        return true;
      `,
      );
    }
    let offset = 0;
    report.focus = dialogFirst
      ? "dialog-open"
      : await moveFocus(() => {
          if (existsSync(file)) offset = readFileSync(file).length;
        });
    await delay(1200);
    if (linux && (dialogFirst || report.focus === "native-tab")) {
      report.nativeButton = "see prior AT-SPI probe";
      const keys = async (...args: string[]) => {
        const run = (...command: string[]) =>
          spawnSync("xdotool", command, { timeout: 5000, encoding: "utf8" });
        const title = run("getactivewindow", "getwindowname").stdout?.trim();
        if (title !== "Fadogen") throw new Error("Left Fadogen");
        if (run(...args).status !== 0) throw new Error("Key failed");
        await delay(1100);
      };
      const count = () =>
        spawnSync("pgrep", ["-c", "-x", "WebKitWebProces"], { encoding: "utf8" }).stdout.trim();
      const stats = () =>
        spawnSync("ps", ["-C", "WebKitWebProces", "-o", "stat=,pcpu=,wchan="], { encoding: "utf8" })
          .stdout.trim()
          .slice(0, 100);
      report.stateBefore = stats();
      report.webProcesses = count();
      if (!dialogFirst) {
        await keys("key", "Return");
      } else {
        await keys("key", "Tab");
        await keys("key", "shift+Tab");
      }
      await delay(1500);
      await keys("type", "web");
      await keys("key", "Tab");
      await keys("type", "demo");
      await keys("key", "Tab");
      await keys("type", "65536");
      await keys("key", "Tab");
      await keys("key", "space");
      await keys("key", "Tab");
      await keys("key", "Return");
      await delay(1500);
      await keys("key", "Escape");
      await delay(1800);
      report.webProcesses += "/" + count();
      report.stateAfter = stats();
      if (child?.pid && child.exitCode === null) child.kill("SIGTERM");
      await delay(2500);
      report.stateEnd = stats();
      report.focusPath = String(await browser.execute("return window.finishProbe()"));
      if (await browser.execute("return !!document.querySelector('[role=dialog]')")) {
        await browser.execute(
          "document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',code:'Escape',bubbles:true,cancelable:true}))",
        );
        await delay(800);
      }
    } else {
      report.nativeButton = nativeButton();
      const steps: { name: string; method: string; focused: boolean; announcement: string }[] = [];
      const position = () => (existsSync(file) ? readFileSync(file).length : 0);
      async function record(
        name: string,
        selector: string,
        pattern: RegExp,
        method: string,
        start: number,
      ) {
        await delay(1300);
        const focused = await browser.execute<boolean, []>(
          `return document.activeElement.matches(${JSON.stringify(selector)})`,
        );
        let announcement = "not-tested";
        if (mac && restore && focused && voice("check") !== "off") {
          const response = spawnSync(
            "swift",
            [path.join(import.meta.dirname, "voice.swift"), "copy", name],
            { timeout: 30000, encoding: "utf8" },
          );
          announcement = response.stdout?.trim() || "unavailable";
        }
        if (report.status === "logging" && existsSync(file)) {
          const speech = readFileSync(file)
            .subarray(start)
            .toString("utf8")
            .split(/\r?\n/)
            .filter((l) => (linux ? /SPEECH OUTPUT:/i.test(l) : /^Speaking \[/.test(l)));
          announcement = speech.some((l) => pattern.test(l))
            ? "name-present"
            : speech.length
              ? "other-speech"
              : "no-speech";
          if (name === "Invalid port")
            report.errorMessage = speech.some((l) => /65535|between 1|port between/i.test(l))
              ? "present"
              : "not-confirmed";
        }
        steps.push({ name, method, focused: Boolean(focused), announcement });
        report.path = JSON.stringify(steps);
      }
      const trigger = 'button[aria-label="Manage processes"]';
      const field = (n: string) => `[role="dialog"] input[name="${n}"]`;
      const nativeKey = async (k: "Tab" | "Return" | "Escape" | "space", source: string) => {
        if (
          !(await browser.execute(
            `return location.pathname==='/projects/manual-app' && document.hasFocus() && document.activeElement.matches(${JSON.stringify(source)})`,
          ))
        )
          return false;
        const key = { Tab: "{TAB}", Return: "{ENTER}", Escape: "{ESC}", space: " " }[k];
        const [cmd, ...args] = linux
          ? ["xdotool", "key", k]
          : windows
            ? [
                "powershell.exe",
                ...powershell,
                "-Command",
                `Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('${key}')`,
              ]
            : ["swift", path.join(import.meta.dirname, "voice.swift"), "key", k];
        const r = spawnSync(cmd, args, { timeout: 15000, encoding: "utf8" });
        await delay(500);
        return r.status === 0 && (!mac || r.stdout?.trim() === "sent");
      };
      const focus = async (sel: string) => {
        await browser.execute(`document.querySelector(${JSON.stringify(sel)})?.focus()`);
      };
      const matches = async (sel: string) =>
        browser.execute<boolean, []>(
          `return document.activeElement.matches(${JSON.stringify(sel)})`,
        );
      await record("Manage processes", trigger, /Manage processes/i, report.focus, offset);
      offset = position();
      let via = !linux && (await nativeKey("Return", trigger));
      if (!(await browser.execute(`return !!document.querySelector('${field("name")}')`))) {
        via = false;
        await $(trigger).click();
      }
      await $(field("name")).waitForDisplayed({ timeout: 5000 });
      await record(
        "Process name",
        field("name"),
        /process name/i,
        via ? "enter" : "driver",
        offset,
      );
      await $(field("name")).setValue("web");
      for (const [prev, next, label] of [
        ["name", "command", "Command"],
        ["command", "port", "Port"],
        ["port", "domain", "Serve on the project domain"],
      ] as const) {
        offset = position();
        via = await nativeKey("Tab", field(prev));
        if (!(await matches(field(next)))) {
          via = false;
          await focus(field(next));
        }
        await record(label, field(next), new RegExp(label, "i"), via ? "tab" : "dom", offset);
        if (next === "command") await $(field(next)).setValue("npm run dev");
      }
      await nativeKey("space", field("domain"));
      if (!(await $(field("domain")).isSelected())) await $(field("domain")).click();
      const save = '[role="dialog"] button[type="submit"]';
      offset = position();
      via = await nativeKey("Tab", field("domain"));
      if (!(await matches(save))) {
        via = false;
        await focus(save);
      }
      await record("Save", save, /\bsave\b/i, via ? "tab" : "dom", offset);
      offset = position();
      via = await nativeKey("Return", save);
      if (
        !(await browser.execute(
          `return !!document.querySelector('input[aria-invalid="true"][name="port"]')`,
        ))
      ) {
        via = false;
        await $(save).click();
      }
      await record(
        "Invalid port",
        'input[name="port"][aria-invalid="true"]',
        /port|invalid|65535/i,
        via ? "enter" : "driver",
        offset,
      );
      offset = position();
      via = await nativeKey("Escape", field("port"));
      if (await browser.execute("return !!document.querySelector('[role=dialog]')")) {
        via = false;
        await browser.execute(
          "document.activeElement.dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',code:'Escape',bubbles:true,cancelable:true}))",
        );
      }
      await record(
        "Return to manager",
        trigger,
        /manage processes/i,
        via ? "escape" : "dom-escape",
        offset,
      );
      report.speechSequence = steps[0].announcement;
    }
  } catch (e) {
    report.status = "probe-error";
    console.info(
      "Probe failed",
      e instanceof Error
        ? e.stack
            ?.split("\n")
            .filter((x) => x.includes("probe.ts"))
            .slice(-2)
        : "unknown",
    );
  } finally {
    if (restore) {
      voice("end");
      await delay(3000);
      if (voice("check") !== "off") report.status = "shutdown-failed";
    }
    if (child?.pid && child.exitCode === null) {
      if (linux) child.kill("SIGTERM");
      else spawnSync(nvda, ["--quit"], { ...quiet, timeout: 15_000 });
    }
    // Never proceed to the next screen with diagnostic logging still active.
    const running = () => child?.pid && child.exitCode === null && child.signalCode === null;
    for (let i = 0; i < 50 && running(); i++) await delay(200);

    if (running()) report.status = "shutdown-failed";

    if (linux && existsSync(file)) {
      await delay(1500);
      const lines = readFileSync(file, "utf8")
        .split(/\r?\n/)
        .filter((l) => /SPEECH OUTPUT:/i.test(l));
      report.utterances = String(lines.length);
      const sequence = [
        /manage processes/i,
        /process name/i,
        /command/i,
        /port/i,
        /serve on the project domain/i,
        /save/i,
        /65535|between 1|port between/i,
        /manage processes/i,
      ];
      let next = 0;
      for (const line of lines) if (sequence[next]?.test(line)) next++;
      report.inOrder = String(next);
      report.names = sequence
        .map((pattern) => (lines.some((l) => pattern.test(l)) ? "yes" : "no"))
        .join(",");
      report.errorMessage = lines.some((l) => sequence[6].test(l)) ? "present" : "not-confirmed";
    }
    writeFileSync(path.join(OUTPUT, "reader-probe.json"), JSON.stringify(report, null, 2));
    console.info("Manage processes", report);
  }
  if (report.status === "shutdown-failed")
    throw new Error("Screen reader has not exited on manual-app");
}
