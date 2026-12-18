import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import path from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { browser } from "@wdio/globals";
import { OUTPUT } from "../paths.ts";

type Box = [number, number, number, number];
type Monitor = { rect: Box; primary: boolean; scale: number };
type NativeView = { monitors: Monitor[]; display: Monitor; frame: Box };

const execute = (cmd: string, ...args: string[]) =>
  execFileSync(cmd, args, { encoding: "utf8", timeout: 12000 }).trim();
const xdo = (...args: string[]) => execute("xdotool", ...args);
const randr = (...args: string[]) => execute("xrandr", ...args);

export async function checkDisplays(screenshot: (name: string) => Promise<void>) {
  if (
    process.env.RUNNER_ENVIRONMENT !== "github-hosted" ||
    process.env.GITHUB_REF !== "refs/heads/codex/qa-multimon" ||
    process.env.FADOGEN_DISPOSABLE_E2E !== "1" ||
    !(await browser.execute(
      "return location.pathname==='/projects/manual-app' && !!document.querySelector('input[name=port][aria-invalid=true]')",
    ))
  )
    throw Error("Not the disposable project");
  const win = xdo("search", "--onlyvisible", "--name", "^Fadogen$").split("\n")[0];
  if (!win || !/^\d+$/.test(win)) throw Error("Expected Fadogen window");
  const shots: unknown[] = [];
  const errors: string[] = [];
  async function verify(label: string, expected: Box, total: number) {
    await delay(1200);
    const xrr = randr("--listactivemonitors");
    const gtk: NativeView = JSON.parse(
      execute("/usr/bin/python3", "-B", path.join(import.meta.dirname, "monitors.py"), win),
    );
    const active = xdo("getactivewindow") === win;
    const report: unknown = await browser.execute(`
    const port=document.querySelector('[name=port]');
    const dialog=document.querySelector('[role=dialog]');
    if(!port||!dialog)return JSON.stringify({missing:true});
    const message=document.getElementById(port.getAttribute("aria-errormessage"));
    const save=dialog.querySelector('button[type=submit]');
    const visible=e=>{
      if(!e)return false;
      const b=e.getBoundingClientRect();
      return b.left>=-1&&b.right<=innerWidth+1&&b.top>=-1&&b.bottom<=innerHeight+1&&b.width>5&&b.height>5&&e.contains(document.elementFromPoint(b.x+b.width/2,b.y+b.height/2));
    };
    return JSON.stringify({viewport:[innerWidth,innerHeight],scale:devicePixelRatio,origin:[screenX,screenY],focus:document.hasFocus()&&document.activeElement===port,readable:[port,message,save].every(visible),draft:document.querySelector('[name=name]')?.value==='web'&&document.querySelector('[name=command]')?.value==='npm run dev'&&document.querySelector('[name=domain]')?.checked===true&&port.value===""&&port.getAttribute("aria-invalid")==="true"&&message?.textContent?.trim()==="Enter a whole number from 1 to 65535.",overflow:dialog.scrollWidth-dialog.clientWidth});
  `);
    if (typeof report !== "string") throw Error("No display report");
    const web = JSON.parse(report);
    const [x, y, w, h] = gtk.frame;
    const [sx, sy, sw, sh] = expected;
    const inside = x >= sx - 1 && y >= sy - 1 && x + w <= sx + sw + 1 && y + h <= sy + sh + 1;
    const topology =
      gtk.monitors.length === total &&
      JSON.stringify(gtk.display.rect) === JSON.stringify(expected) &&
      xrr.includes("Monitors: " + total);
    const item = { label, xrr, gtk, active, inside, topology, web };
    console.info("DISPLAY_REPORT " + JSON.stringify(item));
    shots.push(item);
    if (
      !active ||
      !inside ||
      !topology ||
      !web.focus ||
      !web.draft ||
      !web.readable ||
      web.overflow > 1
    )
      errors.push(label);
    writeFileSync(path.join(OUTPUT, "displays.json"), JSON.stringify({ shots, errors }, null, 2));
    await screenshot("dual-" + label);
  }
  xdo("windowactivate", "--sync", win);
  xdo("windowmove", win, "100", "100");
  await verify("primary", [0, 0, 1440, 900], 2);
  xdo("windowmove", win, "1640", "260");
  await verify("right", [1440, 120, 1920, 1080], 2);
  xdo("windowmove", win, "110", "90");
  await verify("return", [0, 0, 1440, 900], 2);
  xdo("windowmove", win, "1500", "175");
  randr("--output", "DUMMY1", "--mode", "QA1280", "--pos", "1440x120");
  await verify("smaller", [1440, 120, 1280, 800], 2);
  randr("--output", "DUMMY1", "--primary");
  await verify("new-primary", [1440, 120, 1280, 800], 2);
  randr("--output", "DUMMY0", "--primary", "--output", "DUMMY1", "--off");
  await verify("unplug", [0, 0, 1440, 900], 1);
  randr("--output", "DUMMY1", "--mode", "QA1920", "--pos", "1440x120");
  await delay(600);
  xdo("windowmove", win, "2280", "350");
  await verify("reconnect", [1440, 120, 1920, 1080], 2);
  xdo("windowmove", win, "120", "100");
  await verify("end", [0, 0, 1440, 900], 2);
  if (errors.length) throw Error("Display mismatches: " + errors.join(", "));
}
