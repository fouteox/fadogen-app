import { spawn, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { readdirSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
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

export async function probeReaders(variant: string) {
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
  const states = new Set<string>();
  const check = () => {
    if (!linux) return;
    for (const pid of readdirSync("/proc").filter((p) => /^\d+$/.test(p))) {
      try {
        const data = readFileSync("/proc/" + pid + "/status", "utf8");
        if (!/^Name:\s+WebKitWebProces/.test(data)) continue;
        const core = data.match(/CoreDumping:\s*(\d)/)?.[1];
        const wchan = readFileSync("/proc/" + pid + "/wchan", "utf8").slice(0, 40);
        states.add((core === "1" ? "dump:" : "live:") + wchan);
      } catch {}
    }
    report.webProcess = Array.from(states).join(",");
  };
  const timer = setInterval(check, 700);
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
    let offset = 0;
    report.focus = await moveFocus(() => {
      if (existsSync(file)) offset = readFileSync(file).length;
    });
    await delay(1200);
    report.nativeButton = linux ? "tested separately" : nativeButton();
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
    const nativeKey = async (
      k: "Tab" | "Return" | "Escape" | "space" | "65536",
      source: string,
    ) => {
      if (
        !(await browser.execute(
          `return location.pathname==='/projects/manual-app' && document.hasFocus() && document.activeElement.matches(${JSON.stringify(source)})`,
        ))
      )
        return false;
      const key = {
        Tab: "{TAB}",
        Return: "{ENTER}",
        Escape: "{ESC}",
        space: " ",
        "65536": "65536",
      }[k];
      const [cmd, ...args] = linux
        ? k === "65536"
          ? ["xdotool", "type", "--delay", "45", k]
          : ["xdotool", "key", k]
        : windows
          ? [
              "powershell.exe",
              ...powershell,
              "-Command",
              `Add-Type -AssemblyName System.Windows.Forms; [System.Windows.Forms.SendKeys]::SendWait('${key}')`,
            ]
          : ["swift", path.join(import.meta.dirname, "voice.swift"), "key", k];
      const r = spawnSync(cmd, args, { timeout: 15000, encoding: "utf8" });
      await delay(1000);
      return r.status === 0 && (!mac || r.stdout?.trim() === "sent");
    };
    const windowsEnter = async (pass: boolean) => {
      if (
        !(await browser.execute(
          `return location.pathname==='/projects/manual-app' && document.hasFocus() && document.activeElement.matches('input[name="port"]') && document.activeElement.value === '65536';`,
        ))
      )
        return false;
      const script = `
      Add-Type -TypeDefinition @"
using System;
using System.Runtime.InteropServices;
public static class FadogenBenchKey {
  [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extraInfo);
}
"@
function Send-FadogenKey([byte]$key,[byte]$scan,[uint32]$flags) {
  [FadogenBenchKey]::keybd_event($key,$scan,$flags,[UIntPtr]::Zero)
  Start-Sleep -Milliseconds 80
}
${pass ? "Send-FadogenKey 45 82 1; Send-FadogenKey 113 60 0; Send-FadogenKey 113 60 2; Send-FadogenKey 45 82 3; Start-Sleep -Milliseconds 500" : ""}
Send-FadogenKey 13 28 0
Send-FadogenKey 13 28 2
`;
      const r = spawnSync("powershell.exe", [...powershell, "-Command", script], {
        timeout: 15000,
        encoding: "utf8",
      });
      await delay(1200);
      return r.status === 0;
    };
    const focus = async (sel: string) => {
      await browser.execute(`document.querySelector(${JSON.stringify(sel)})?.focus()`);
    };
    const matches = async (sel: string) =>
      browser.execute<boolean, []>(`return document.activeElement.matches(${JSON.stringify(sel)})`);
    await record("Manage processes", trigger, /Manage processes/i, report.focus, offset);
    offset = position();
    let via = !linux && (await nativeKey("Return", trigger));
    if (!(await browser.execute(`return !!document.querySelector('${field("name")}')`))) {
      via = false;
      await $(trigger).click();
    }
    await $(field("name")).waitForDisplayed({ timeout: 5000 });
    await record("Process name", field("name"), /process name/i, via ? "enter" : "driver", offset);
    const fill = async (n: string, value: string) => {
      await browser.execute(`
        const input=document.querySelector('${field(n)}');
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(input,${JSON.stringify(value)});
        input.dispatchEvent(new Event('input',{bubbles:true}));
      `);
      await delay(400);
    };
    await fill("name", "web");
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
      if (next === "command") await fill("command", "npm run dev");
      if (next === "port") {
        await browser.execute(`
          const p = document.activeElement;
          const state = {keys:0, submissions:0, focus:0, blur:0};
          document.body.dataset.direct = JSON.stringify(state);
          const note = key => { state[key]++; document.body.dataset.direct = JSON.stringify(state); };
          p.addEventListener("keydown", event => { if (event.key === "Enter" || event.keyCode === 13) note("keys"); });
          p.form.addEventListener("submit", () => note("submissions"));
          p.addEventListener("focus", () => note("focus"));
          p.addEventListener("blur", () => note("blur"));
        `);
        const present = async () =>
          browser.execute(`return document.activeElement.value === '65536';`);
        if (variant.endsWith("driver")) {
          await $(field("port")).setValue("65536");
          report.typed = "driver";
        } else if (variant.endsWith("prefill")) {
          await fill("port", "65536");
          report.typed = "prefill";
        } else {
          await nativeKey("65536", field("port"));
          report.typed = "native";
          if (
            !(await present()) &&
            (await matches(field("port"))) &&
            (await browser.execute(
              `return location.pathname==='/projects/manual-app' && document.hasFocus();`,
            ))
          ) {
            spawnSync("xdotool", ["key", "ctrl+a"], { ...quiet, timeout: 5000 });
            await nativeKey("65536", field("port"));
            report.typed = "native-retry";
          }
        }
        if (!(await present())) {
          await fill("port", "65536");
          report.typed = "fallback";
        }
        if (!variant.startsWith("save")) break;
      }
    }

    if (variant === "baseline") {
      offset = position();
      via = true;
    } else if (!variant.startsWith("save")) {
      offset = position();
      via = windows ? await windowsEnter(false) : await nativeKey("Return", field("port"));
      report.firstEnter = String(await browser.execute(`return document.body.dataset.direct;`));
      report.attempts = "1";
      if (
        (await matches(field("port"))) &&
        !(await matches('input[name="port"][aria-invalid=true]'))
      ) {
        await delay(700);
        via = windows ? await windowsEnter(true) : await nativeKey("Return", field("port"));
        report.attempts = "2";
      }
    } else {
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
    }
    await record(
      "Invalid port",
      variant === "baseline" ? 'input[name="port"]' : 'input[name="port"][aria-invalid="true"]',
      /port|invalid|65535/i,
      via ? "enter" : "driver",
      offset,
    );
    report.association = String(
      await browser.execute(`
      const p=document.activeElement;
      const err=document.getElementById(p.getAttribute('aria-errormessage'));
      const desc=document.getElementById(p.getAttribute('aria-describedby'));
      const invalid = p.getAttribute('aria-invalid')==='true';
      return JSON.stringify({invalid,error:!!err,description:!!desc,range:!!(err||desc)?.textContent?.includes("65535")});
    `),
    );
    report.caret = String(
      await browser.execute(
        `return document.activeElement.value === '65536' && document.activeElement.selectionStart === 5 && document.activeElement.selectionEnd === 5;`,
      ),
    );
    report.afterEnter = String(await browser.execute(`return document.body.dataset.direct;`));
    offset = position();
    // Give the live region time to speak before Escape interrupts it.
    await delay(4500);
    if (
      linux &&
      (await browser.execute(
        `return location.pathname==='/projects/manual-app' && document.hasFocus() && document.activeElement.matches('input[name="port"]') && document.activeElement.value === '65536';`,
      ))
    ) {
      const snapshot = () =>
        browser.execute(`
          const p=document.querySelector('[role=dialog] input[name=port]');
          const c=document.querySelector('[role=dialog] input[name=command]');
          return JSON.stringify({port:p?.value==='65536'?'original':p?.value===''?'empty':'other',cmd:c?.value==='npm run dev'?'original':'other',focus:document.activeElement===p,enabled:document.queryCommandEnabled('undo'),observed:document.body.dataset.undo});
        `);
      await browser.execute(
        `document.body.dataset.undo='none'; document.addEventListener('keydown',e=>{ if(e.key==='z'&&e.ctrlKey)document.body.dataset.undo='received'; },true);`,
      );
      report.beforeUndo = String(await snapshot());
      spawnSync("xdotool", ["key", "--clearmodifiers", "ctrl+z"], { ...quiet, timeout: 5000 });
      await delay(800);
      report.afterUndo = String(await snapshot());
      report.undoByCommand = String(
        await browser.execute(
          `return document.activeElement.matches('input[name=port]') && document.activeElement.value === '65536' && document.execCommand('undo')`,
        ),
      );
      await delay(600);
      report.afterCommand = String(await snapshot());
    }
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

    if (linux && running()) {
      child?.kill("SIGKILL");
      await delay(1200);
      report.orcaExit = "forced";
    }
    clearInterval(timer);
    check();
    if (running()) report.status = "shutdown-failed";

    if ((linux || windows) && existsSync(file)) {
      await delay(1500);
      const lines = readFileSync(file, "utf8")
        .split(/\r?\n/)
        .filter((l) => (linux ? /SPEECH OUTPUT:/i.test(l) : /^Speaking \[/.test(l)));
      report.utterances = String(lines.length);
      const sequence = !variant.startsWith("save")
        ? [
            /manage processes/i,
            /process name/i,
            /command/i,
            /65[ ,.]*535/i,
            /whole number|enter a port/i,
            /manage processes/i,
          ]
        : [
            /manage processes/i,
            /process name/i,
            /command/i,
            /port/i,
            /serve on the project domain/i,
            /save/i,
            /65[ ,.]*535|between 1|port between/i,
            /manage processes/i,
          ];
      let next = 0;
      for (const line of lines) if (sequence[next]?.test(line)) next++;
      report.inOrder = String(next);
      report.position = lines
        .filter((l) =>
          /manage processes|process name|command|port|serve on the project domain|save|invalid|whole number|65[ ,.]?535/i.test(
            l,
          ),
        )
        .map((l) =>
          /65[ ,.]?535/i.test(l)
            ? "range"
            : /whole number|enter a port/i.test(l)
              ? "guidance"
              : /invalid/i.test(l)
                ? "invalid"
                : /port/i.test(l)
                  ? "port"
                  : /save/i.test(l)
                    ? "save"
                    : /manage processes/i.test(l)
                      ? "manage"
                      : "field",
        )
        .join(",");
      const save = lines.findIndex((line) =>
        !variant.startsWith("save") ? /65[ ,.]*535/i.test(line) : /\bsave\b/i.test(line),
      );
      const afterSave = lines.slice(save + 1);
      const firstPort = lines.findIndex((line) => /65[ ,.]*535/i.test(line));
      report.earlyInvalid = String(
        firstPort < 0 || lines.slice(0, firstPort).some((line) => /invalid/i.test(line)),
      );
      report.rangeAfterSave = String(
        afterSave.flatMap((line) => line.match(/65[ ,.]*535/g) ?? []).length,
      );
      report.errorAfterSave = String(
        afterSave.flatMap((line) => line.match(/whole number|enter a port/gi) ?? []).length,
      );
      report.names = sequence
        .map((pattern) => (lines.some((l) => pattern.test(l)) ? "yes" : "no"))
        .join(",");
      report.errorCount = String(lines.filter((l) => /whole number|enter a port/i.test(l)).length);
      report.rangeCount = String(lines.flatMap((l) => l.match(/65[ ,.]*535/g) ?? []).length);
      report.errorMessage = lines.some((l) => /whole number|enter a port/i.test(l))
        ? "present"
        : "not-confirmed";
    }
    report.variant = variant;
    console.log(
      "ORCA RESULT",
      variant,
      report.status,
      report.inOrder,
      report.errorCount,
      report.rangeCount,
    );
    writeFileSync(
      path.join(OUTPUT, "reader-" + variant + ".json"),
      JSON.stringify(report, null, 2),
    );
    console.info("Manage processes", report);
  }
  if (report.status === "shutdown-failed")
    throw new Error("Screen reader has not exited on manual-app");
}
